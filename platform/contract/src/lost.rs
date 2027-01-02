//! A lost phone. Its finder holds a live session at the issuer, the token of the app and the secret
//! of the device.
use crate::fixture::opened;
use crate::issuer::{Deployment, ORIGIN};
use crate::lab::{App, Lab};
use crate::world::{Case, Check, Fail, Fault, Faulty, World, case, refused, same};
use futures_util::future::{join, join_all};
use platform_identity::{Error, Host, Requested, WebRequest};
use platform_store::{Row, StoreError, Value};

pub fn cases() -> Vec<Case> {
    vec![
        case!(a_lost_phone_opens_nothing_new),
        case!(recovery_helps_the_person_and_not_the_finder),
        case!(a_code_works_once, without "version"),
        case!(time_that_runs_out_during_a_request_counts, without "before"),
        case!(a_lost_reply_uses_up_no_code),
        case!(a_code_counts_without_a_reported_loss),
        case!(refused_tries_leave_the_person_their_way_back),
        case!(a_lock_by_an_administrator_ends_unused_registrations),
    ]
}
const LOCKED: Error = Error::Forbidden("approval");

/// The issuer still knows the phone, and that must not be enough.
async fn finder_is_out(lab: &Lab<'_>, name: &str) -> Result<(), Fail> {
    lab.minute().await?;
    for code in [None, Some("0000-0000-0000-0000-0000-0000")] {
        let session = lab.sign_in(name, code).await.map(drop);
        refused("a session for the finder", session, &LOCKED)?;
        let device = lab.register(name, code).await.map(drop);
        refused("a device for the finder", device, &LOCKED)?;
    }
    Ok(())
}

async fn a_lost_phone_opens_nothing_new(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let (host, root) = (lab.host(), lab.root().await?);
        let (here, ann) = lab.person(&root, "ann").await?;
        let elsewhere = lab.sign_in("ann", None).await?;
        let (lost, kept, unused) = (
            lab.register("ann", None).await?,
            lab.register("ann", None).await?,
            lab.register("ann", None).await?,
        );
        let (phone, _) = (lab.call(&lost).await?, lab.call(&kept).await?);
        let open = lab.open(&phone, &Requested::Personal).await?;
        // The finder prepared a code, and a device reports nothing.
        let early = lab.identity.approve(&host, &ann).await?;
        let by_device = lab
            .identity
            .remove_device(&host, &phone, &kept.id, true)
            .await;
        refused("a device", by_device, &Error::Forbidden("session"))?;

        lab.identity
            .remove_device(&host, &ann, &lost.id, true)
            .await?;
        let no = Error::Forbidden("device");
        refused("the lost phone", lab.call(&lost).await.map(drop), &no)?;
        refused("a new registration", lab.call(&unused).await.map(drop), &no)?;
        refused(
            "an edit that the phone began",
            crate::lab::edit(&open, platform_store::Plan::new(), "r").await,
            &Error::Forbidden("access"),
        )?;
        refused(
            "the other session",
            lab.visit(&elsewhere).await.map(drop),
            &Error::SignIn("session"),
        )?;
        refused(
            "a code from before the loss",
            lab.sign_in("ann", Some(early.expose())).await.map(drop),
            &LOCKED,
        )?;
        finder_is_out(&lab, "ann").await?;

        // This session and the other phone go on, and the session lets one new phone in.
        let ann = lab.visit(&here).await?;
        lab.call(&kept).await?;
        let code = lab.identity.approve(&host, &ann).await?;
        let typed = code.expose().to_lowercase();
        let new = lab.register("ann", Some(&typed)).await?;
        lab.call(&new).await?;
        let twice = lab.register("ann", Some(code.expose())).await;
        refused("the same code again", twice.map(drop), &LOCKED)?;

        // An approval that nobody used for 15 minutes.
        let code = lab.identity.approve(&host, &ann).await?;
        let space = lab.opened(ann.id().as_str()).await?;
        let over = Row::new().set("approval_until", Value::InSeconds(0));
        space.set(&opened::SIGN_IN, &over).await?;
        let late = lab.register("ann", Some(code.expose())).await;
        refused("an old code", late.map(drop), &LOCKED)?;
        finder_is_out(&lab, "ann").await?;

        lab.identity.stop_approvals(&host, &ann).await?;
        lab.register("ann", None).await?;
    }
    Ok(String::new())
}

async fn recovery_helps_the_person_and_not_the_finder(w: &World<'_>) -> Check {
    // Personal: nobody else administers it, so a code from the first setup opens one session.
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let code = lab.identity.recovery_code(&host, &root, None).await?;
    for current in [None, Some("wrong")] {
        refused(
            "another code without the first",
            lab.identity.recovery_code(&host, &root, current).await,
            &Error::Forbidden("recovery code"),
        )?;
    }
    let lost = lab.register("root", None).await?;
    lab.call(&lost).await?;
    let reporter = lab.sign_in("root", None).await?;
    let person = lab.visit(&reporter).await?;
    lab.identity
        .remove_device(&host, &person, &lost.id, true)
        .await?;
    finder_is_out(&lab, "root").await?;
    // A device with it would leave the person without any session.
    refused(
        "a device with the recovery code",
        lab.register("root", Some(code.expose())).await.map(drop),
        &LOCKED,
    )?;
    let back = lab.sign_in("root", Some(code.expose())).await?;
    refused(
        "a session from before the recovery",
        lab.visit(&reporter).await.map(drop),
        &Error::SignIn("session"),
    )?;
    let person = lab.visit(&back).await?;
    refused(
        "the code again",
        lab.sign_in("root", Some(code.expose())).await.map(drop),
        &LOCKED,
    )?;
    finder_is_out(&lab, "root").await?;
    lab.identity.recovery_code(&host, &person, None).await?;
    let approval = lab.identity.approve(&host, &person).await?;
    let new = lab.register("root", Some(approval.expose())).await?;
    lab.call(&new).await?;

    // Company: an administrator hands out the code.
    let lab = Lab::new(w, Deployment::Company).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let (stolen, ann) = lab.person(&root, "ann").await?;
    refused(
        "a recovery code in the company",
        lab.identity.recovery_code(&host, &ann, None).await,
        &Error::Forbidden("issuer"),
    )?;
    refused(
        "a code by somebody else",
        lab.identity.approve_for(&host, &ann, root.id()).await,
        &Error::Forbidden("administrator"),
    )?;
    let code = lab.identity.approve_for(&host, &root, ann.id()).await?;
    refused(
        "a session from before the report",
        lab.visit(&stolen).await.map(drop),
        &Error::SignIn("session"),
    )?;
    finder_is_out(&lab, "ann").await?;
    let back = lab.sign_in("ann", Some(code.expose())).await?;
    lab.visit(&back).await?;
    finder_is_out(&lab, "ann").await?;
    Ok("before and after the recovery".into())
}

async fn a_code_works_once(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, browser) = (lab.host(), lab.sign_in("root", None).await?);
    let root = lab.visit(&browser).await?;
    let code = lab.identity.recovery_code(&host, &root, None).await?;
    // Reporting a loss does not need the device any more.
    let gone = lab.register("root", None).await?;
    for _ in 0..2 {
        let root = lab.visit(&browser).await?;
        let report = lab.identity.remove_device(&host, &root, &gone.id, true);
        report.await?;
    }
    lab.meeting.of(5, &opened::SIGN_IN);
    let all = join_all((0..5).map(|_| lab.sign_in("root", Some(code.expose())))).await;
    let mut won = Vec::new();
    for one in all {
        match one {
            Ok(browser) => won.push(browser),
            Err(error) => refused::<()>("a second recovery", Err(error), &LOCKED)?,
        }
    }
    same("recoveries", &won.len(), &1)?;

    let (browser, ann) = lab.person(&lab.visit(&won[0]).await?, "ann").await?;
    lab.identity
        .remove_device(&host, &ann, &gone.id, true)
        .await?;
    let ann = lab.visit(&browser).await?;
    let approval = lab.identity.approve(&host, &ann).await?;
    let code = Some(approval.expose());
    lab.meeting.of(6, &opened::SIGN_IN);
    let (sessions, devices) = join(
        join_all((0..3).map(|_| lab.sign_in("ann", code))),
        join_all((0..3).map(|_| lab.register("ann", code))),
    )
    .await;
    let devices = devices.into_iter().map(|r| r.map(drop));
    let mut fine = 0;
    for one in sessions.into_iter().map(|r| r.map(drop)).chain(devices) {
        match one {
            Ok(()) => fine += 1,
            lost => refused("a second use", lost, &LOCKED)?,
        }
    }
    same("uses of an approval", &fine, &1)?;
    Ok("1 of 5 recoveries, 1 of 6 approvals".into())
}

/// The request reads while there is time, and commits when there is none.
async fn time_that_runs_out_during_a_request_counts(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, browser) = (lab.host(), lab.sign_in("root", None).await?);
    let root = lab.visit(&browser).await?;
    let app = lab.register("root", None).await?;
    let space = lab.opened(root.id().as_str()).await?;
    let second = |column| Row::new().set(column, Value::InSeconds(1));
    // The second reader of the table lets the first one go on.
    space.set(&opened::DEVICE, &second("confirm_by")).await?;
    lab.meeting.of(2, &opened::DEVICE);
    let (call, listed) = join(lab.call(&app), async {
        (w.pause)(1_100).await;
        lab.identity.devices(&host, &root).await
    })
    .await;
    listed?;
    let no = Error::Forbidden("device");
    refused("a first use that came too late", call.map(drop), &no)?;

    let report = lab.identity.remove_device(&host, &root, &app.id, true);
    report.await?;
    let root = lab.visit(&browser).await?;
    let code = lab.identity.approve(&host, &root).await?;
    space
        .set(&opened::SIGN_IN, &second("approval_until"))
        .await?;
    lab.meeting.of(2, &opened::SIGN_IN);
    let (session, visited) = join(lab.sign_in("root", Some(code.expose())), async {
        (w.pause)(1_100).await;
        lab.visit(&browser).await
    })
    .await;
    visited?;
    refused("a code that came too late", session.map(drop), &LOCKED)?;
    Ok(String::new())
}

/// The commit arrives and its reply does not, the next read fails as well, or the commit arrives
/// late. Whoever gave the code gets what it opens, once.
async fn a_lost_reply_uses_up_no_code(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let root = lab.root().await?;
    for fault in [Fault::Lose, Fault::Cut, Fault::Hold] {
        let (name, other) = (format!("ann-{fault:?}"), format!("bob-{fault:?}"));
        let (_, ann) = lab.person(&root, &name).await?;
        let faulty = Faulty::new(w.store);
        let host = Host {
            db: &faulty,
            ..lab.host()
        };
        // A late copy must find that its work is done.
        let settled = async |what: &str| -> Result<(), Fail> {
            same(what, &faulty.over(), &true)?;
            if fault == Fault::Hold && faulty.deliver().await.is_ok() {
                return Err(Fail::Violation(format!("{what}: the late copy counts too")));
            }
            Ok(())
        };
        let what = format!("{fault:?}");
        let got = |error: Error| Fail::Violation(format!("{what}: {error}"));
        // The windows of the address and of the person come before the commit in question.
        let third = [Fault::None, Fault::None, fault];

        faulty.plan([fault]);
        let recovery = lab.identity.recovery_code(&host, &ann, None).await;
        let recovery = recovery.map_err(got)?;
        settled("a recovery code").await?;
        let lost = lab.register(&name, None).await?;
        lab.identity
            .remove_device(&lab.host(), &ann, &lost.id, true)
            .await?;

        let assertion = lab.assertion(&name);
        let request = WebRequest {
            assertion: assertion.as_deref(),
            origin: Some(ORIGIN),
            ..WebRequest::default()
        };
        faulty.plan(third);
        let (address, code) = (lab.address(), Some(recovery.expose()));
        let session = lab.identity.open_session(&host, &request, &address, code);
        let session = session.await.map_err(got)?;
        settled("a session").await?;
        let back = lab
            .visit(&Lab::browser(&session, assertion.clone()))
            .await?;
        refused(
            "the recovery code again",
            lab.sign_in(&name, code).await.map(drop),
            &LOCKED,
        )?;

        faulty.plan([fault]);
        let approval = lab.identity.approve(&host, &back).await.map_err(got)?;
        settled("an approval").await?;
        faulty.plan(third);
        let (token, code) = (lab.app_token(&name), Some(approval.expose()));
        let made = lab
            .identity
            .register_device(&host, Some(&token), &lab.address(), "phone", code)
            .await
            .map_err(got)?;
        settled("a device").await?;
        lab.call(&App {
            token,
            credential: made.credential.expose().into(),
            id: made.id,
        })
        .await?;
        let listed = lab.identity.devices(&lab.host(), &back).await?;
        same("devices", &listed.len(), &1)?;
        refused(
            "the approval again",
            lab.register(&name, code).await.map(drop),
            &LOCKED,
        )?;

        // An administrator locks somebody out and hands over a code.
        let (_, bob) = lab.person(&root, &other).await?;
        faulty.plan([fault]);
        let code = lab.identity.approve_for(&host, &root, bob.id()).await;
        let code = code.map_err(got)?;
        settled("an approval for somebody").await?;
        lab.sign_in(&other, Some(code.expose())).await?;

        // Nothing arrived, so the person tries again with the same code.
        let code = lab.identity.approve(&lab.host(), &back).await?;
        faulty.plan([Fault::None, Fault::None, Fault::Refuse]);
        let (address, code) = (lab.address(), Some(code.expose()));
        let offline = lab.identity.open_session(&host, &request, &address, code);
        refused(
            "a session without a database",
            offline.await.map(drop),
            &Error::Store(StoreError::Unavailable("offline".into())),
        )?;
        lab.sign_in(&name, code).await?;
    }
    Ok("6 commits, 3 ways".into())
}

/// A laptop with an open session is gone, and nobody reported it.
async fn a_code_counts_without_a_reported_loss(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, laptop) = (lab.host(), lab.sign_in("root", None).await?);
    let root = lab.visit(&laptop).await?;
    let code = lab.identity.recovery_code(&host, &root, None).await?;
    let code = Some(code.expose());
    for wrong in ["", "wrong", "0000-0000-0000-0000-0000-0000"] {
        let session = lab.sign_in("root", Some(wrong)).await.map(drop);
        refused("a session with a wrong code", session, &LOCKED)?;
        let device = lab.register("root", Some(wrong)).await.map(drop);
        refused("a device with a wrong code", device, &LOCKED)?;
    }
    let device = lab.register("root", code).await.map(drop);
    refused("a device with the recovery code", device, &LOCKED)?;
    lab.visit(&laptop).await?;

    let back = lab.sign_in("root", code).await?;
    refused(
        "the laptop",
        lab.visit(&laptop).await.map(drop),
        &Error::SignIn("session"),
    )?;
    let root = lab.visit(&back).await?;
    let again = lab.sign_in("root", code).await.map(drop);
    refused("the recovery code again", again, &LOCKED)?;
    // The issuer alone is still enough, because nothing was reported.
    lab.sign_in("root", None).await?;
    lab.identity.recovery_code(&host, &root, None).await?;

    let lab = Lab::new(w, Deployment::Company).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let code = lab.identity.approve(&host, &root).await?;
    let wrong = lab.sign_in("root", Some("wrong")).await.map(drop);
    refused("a wrong code in the company", wrong, &LOCKED)?;
    lab.register("root", Some(code.expose())).await?;
    let again = lab.register("root", Some(code.expose())).await.map(drop);
    refused("the approval again", again, &LOCKED)?;
    Ok(String::new())
}

/// The finder asks for the person again and again, each time from another address.
async fn refused_tries_leave_the_person_their_way_back(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let (host, root) = (lab.host(), lab.root().await?);
        let (browser, ann) = lab.person(&root, "ann").await?;
        let gone = lab.register("ann", None).await?;
        lab.identity
            .remove_device(&host, &ann, &gone.id, true)
            .await?;
        let ann = lab.visit(&browser).await?;
        let session = lab.identity.approve(&host, &ann).await?;
        lab.minute().await?;
        for i in 0..12 {
            let code = (i % 2 == 0).then_some("0000-0000-0000-0000-0000-0000");
            let tried = lab.sign_in("ann", code).await.map(drop);
            refused("a session for the finder", tried, &LOCKED)?;
            let tried = lab.register("ann", code).await.map(drop);
            refused("a device for the finder", tried, &LOCKED)?;
        }
        let back = lab.sign_in("ann", Some(session.expose())).await;
        let back = back.map_err(|e| Fail::Violation(format!("the person with a code: {e}")))?;
        let ann = lab.visit(&back).await?;
        let device = lab.identity.approve(&host, &ann).await?;
        lab.register("ann", Some(device.expose())).await?;

        // Every try counts for its address, also a refused one.
        let (token, address) = (lab.app_token("ann"), lab.address());
        for i in 0..11 {
            let tried = lab
                .identity
                .register_device(&host, Some(&token), &address, "phone", None)
                .await
                .map(drop);
            let want = if i < 10 { &LOCKED } else { &Error::Limited };
            refused("the address of the finder", tried, want)?;
        }
    }

    // Nothing was reported, so the sign-in that the phone keeps does open sessions.
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let code = lab.identity.recovery_code(&host, &root, None).await?;
    lab.minute().await?;
    for _ in 0..10 {
        lab.sign_in("root", None).await?;
    }
    let more = lab.sign_in("root", None).await.map(drop);
    refused("session 11", more, &Error::Limited)?;
    let back = lab.sign_in("root", Some(code.expose())).await;
    let back = back.map_err(|e| Fail::Violation(format!("the recovery code: {e}")))?;
    // Codes have a window of their own.
    let root = lab.visit(&back).await?;
    for i in 0..10 {
        let code = lab.identity.approve(&host, &root).await?;
        let made = lab.register("root", Some(code.expose())).await.map(drop);
        if i < 9 {
            made?;
        } else {
            refused("code 11", made, &Error::Limited)?;
            lab.minute().await?;
            lab.register("root", Some(code.expose())).await?;
        }
    }
    Ok("12 refused sessions and devices, 10 accepted codes".into())
}

async fn a_lock_by_an_administrator_ends_unused_registrations(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let (host, root) = (lab.host(), lab.root().await?);
        lab.person(&root, "ann").await?;
        let (used, unused) = (
            lab.register("ann", None).await?,
            lab.register("ann", None).await?,
        );
        let ann = lab.call(&used).await?;
        lab.identity.approve_for(&host, &root, ann.id()).await?;
        refused(
            "a first use after the lock",
            lab.call(&unused).await.map(drop),
            &Error::Forbidden("device"),
        )?;
        lab.call(&used).await?;
    }
    Ok(String::new())
}
