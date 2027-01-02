//! Web sessions, devices and their limits.
use crate::fixture::{NOTES, opened};
use crate::issuer::{Deployment, NOW, ORIGIN, with};
use crate::lab::{App, Browser, Lab, kept, settings};
use crate::world::{Case, Check, Fail, World, case, refused, same};
use futures_util::future::{join, join_all};
use platform_identity::{ApiRequest, Error, Requested, WebRequest, sweep};
use platform_store::{Plan, Row, Value};
use serde_json::json;

pub fn cases() -> Vec<Case> {
    vec![
        case!(a_web_sign_in_works_once_in_its_browser, without "version"),
        case!(a_session_needs_the_own_origin_and_a_strict_cookie),
        case!(a_session_ends_at_sign_out_and_in_time),
        case!(an_app_token_opens_no_web_session),
        case!(an_app_needs_its_token_and_its_device_secret),
        case!(an_unused_registration_lasts_300_seconds),
        case!(a_person_has_at_most_20_devices, without "version"),
        case!(without_personal_reading_no_device_joins),
        case!(attempts_are_counted_in_the_database, without "room"),
        case!(only_digests_are_stored),
        case!(the_sweep_takes_only_what_is_over),
        case!(a_sign_out_beside_a_loss_report_ends_the_session),
    ]
}
fn over() -> Row {
    Row::new().set("until", Value::InSeconds(0))
}

async fn a_web_sign_in_works_once_in_its_browser(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    // The mock issuer refuses a page or an exchange without PKCE S256.
    let (cookies, state, code) = lab.at_issuer("root", None).await?;
    let (other, _, _) = lab.at_issuer("root", None).await?;
    let finish = async |cookies: Option<&str>, state: &str| {
        let host = lab.host();
        let done = lab
            .identity
            .finish_sign_in(&host, cookies, state, &code)
            .await?;
        Ok::<_, Error>(Lab::browser(&done, None))
    };
    for (what, cookies, state, why) in [
        ("no browser", None, state.as_str(), "no cookie"),
        ("another browser", Some(other.as_str()), &state, "state"),
        ("another state", Some(&cookies), "state", "state"),
    ] {
        let answer = finish(cookies, state).await.map(drop);
        refused(what, answer, &Error::SignIn(why))?;
    }
    lab.meeting.of(5, &opened::FLOW);
    let all = join_all((0..5).map(|_| finish(Some(&cookies), &state))).await;
    let (won, lost): (Vec<_>, Vec<_>) = all.into_iter().partition(Result::is_ok);
    same("sessions", &won.len(), &1)?;
    for lost in lost {
        // Only one of them reached the issuer, which would refuse a second use of the code too.
        let over = Error::SignIn("sign-in is over");
        if lost.as_ref().err() == Some(&Error::SignIn("code")) {
            return Err(Fail::Violation("the code went to the issuer twice".into()));
        }
        refused("a second return", lost.map(drop), &over)?;
    }
    for browser in won {
        let person = lab.visit(&browser?).await?;
        same("the administrator", &person.device(), &None)?;
    }
    // The person waited too long at the issuer.
    let (cookies, state, code) = lab.at_issuer("root", None).await?;
    lab.opened("identity")
        .await?
        .set(&opened::FLOW, &over())
        .await?;
    let host = lab.host();
    let late = lab
        .identity
        .finish_sign_in(&host, Some(&cookies), &state, &code)
        .await;
    refused(
        "a late return",
        late.map(drop),
        &Error::SignIn("sign-in is over"),
    )?;
    Ok("1 of 5 returns".into())
}

async fn a_session_needs_the_own_origin_and_a_strict_cookie(w: &World<'_>) -> Check {
    let others = [
        None,
        Some("null"),
        Some("http://app.example.com"),
        Some("https://app.example.com:444"),
        Some("https://app.example.com.evil.example"),
    ];
    let no = Error::Forbidden("origin");
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let host = lab.host();
        let assertion = lab.assertion("root");
        for origin in others {
            let request = WebRequest {
                assertion: assertion.as_deref(),
                origin,
                ..WebRequest::default()
            };
            let opened = lab
                .identity
                .open_session(&host, &request, "address", None)
                .await;
            refused("a session from elsewhere", opened.map(drop), &no)?;
            let begun = lab
                .identity
                .begin_sign_in(&host, origin, "address", None)
                .await;
            refused("a sign-in from elsewhere", begun.map(drop), &no)?;
        }
        let browser = lab.sign_in("root", None).await?;
        for origin in others.into_iter().chain([Some(ORIGIN)]) {
            let request = WebRequest {
                cookies: Some(&browser.cookies),
                assertion: browser.assertion.as_deref(),
                origin,
                writes: true,
            };
            let wrote = lab.identity.session(&host, &request).await.map(drop);
            if origin == Some(ORIGIN) {
                wrote?;
            } else {
                refused("a write from elsewhere", wrote, &no)?;
            }
        }
        lab.visit(&browser).await?;
    }

    // The strict cookie, for eight hours or as long as the proof.
    let lab = Lab::new(w, Deployment::Personal).await?;
    for (proof, lasts) in [(86_400, 28_800), (900, 900)] {
        let claims = lab.issuer.web_claims(&lab.subject("root"));
        let assertion = lab.issuer.sign(&with(claims, &json!({"exp": NOW + proof})));
        let request = WebRequest {
            assertion: Some(&assertion),
            origin: Some(ORIGIN),
            ..WebRequest::default()
        };
        let session = lab
            .identity
            .open_session(&lab.host(), &request, &lab.address(), None)
            .await?;
        same("cookies", &session.set_cookies.len(), &1)?;
        let cookie = session.set_cookies[0].expose();
        let (value, rules) = cookie.split_once("; ").unwrap_or_default();
        same("the name", &value.starts_with("__Host-session="), &true)?;
        let want = format!("Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={lasts}");
        same("the rules", &rules, &want.as_str())?;
    }
    Ok(String::new())
}

async fn a_session_ends_at_sign_out_and_in_time(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let (one, two) = (
            lab.sign_in("root", None).await?,
            lab.sign_in("root", None).await?,
        );
        let person = lab.visit(&one).await?;
        let gone = lab.identity.sign_out(&lab.host(), &person).await?;
        same("kept cookies", &kept(&[gone]), &String::new())?;
        let no = Error::SignIn("session");
        refused("a signed-out session", lab.visit(&one).await.map(drop), &no)?;
        lab.visit(&two).await?;
        lab.opened(two.person.as_str())
            .await?
            .set(&opened::SESSION, &over())
            .await?;
        refused("a session over time", lab.visit(&two).await.map(drop), &no)?;
        let new = lab.sign_in("root", None).await?;
        lab.visit(&new).await?;

        // A cookie names its person, and the secret belongs to that person only.
        let (_, secret) = new.cookies.split_once('.').unwrap_or_default();
        let root = lab.visit(&new).await?;
        let (bob, _) = lab.person(&root, "bob").await?;
        for cookies in [
            format!("__Host-session={}.{secret}", bob.person.as_str()),
            format!("__Host-session={}.wrong", new.person.as_str()),
            "__Host-session=identity".into(),
            format!("session={}.{secret}", new.person.as_str()),
        ] {
            let forged = Browser {
                cookies,
                ..new.clone()
            };
            if !matches!(lab.visit(&forged).await, Err(Error::SignIn(_))) {
                return Err(Fail::Violation("a made-up cookie was accepted".into()));
            }
        }
    }
    Ok(String::new())
}

async fn an_app_token_opens_no_web_session(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let browser = lab.sign_in("root", None).await?;
    let root = lab.visit(&browser).await?;
    let (bob, _) = lab.person(&root, "bob").await?;
    let stolen = lab.app_token("root");
    let request = WebRequest {
        assertion: Some(&stolen),
        origin: Some(ORIGIN),
        writes: true,
        cookies: None,
    };
    let no = Error::SignIn("signature, issuer or audience");
    let opened = lab
        .identity
        .open_session(&lab.host(), &request, &lab.address(), None)
        .await;
    refused("a session for an app token", opened.map(drop), &no)?;
    let with_cookie = Browser {
        assertion: Some(stolen),
        ..browser.clone()
    };
    refused(
        "an app token beside a cookie",
        lab.visit(&with_cookie).await.map(drop),
        &no,
    )?;
    // The cookie of one person behind the Access session of another.
    let mixed = Browser {
        assertion: bob.assertion,
        ..browser
    };
    refused(
        "two people in one request",
        lab.visit(&mixed).await.map(drop),
        &Error::Forbidden("person"),
    )?;

    let lab = Lab::new(w, Deployment::Company).await?;
    let request = WebRequest {
        assertion: Some(&lab.app_token("root")),
        origin: Some(ORIGIN),
        ..WebRequest::default()
    };
    let opened = lab
        .identity
        .open_session(&lab.host(), &request, &lab.address(), None)
        .await;
    refused(
        "a company session for an app token",
        opened.map(drop),
        &Error::SignIn("no such sign-in here"),
    )?;
    Ok(String::new())
}

async fn an_app_needs_its_token_and_its_device_secret(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let root = lab.root().await?;
        lab.person(&root, "bob").await?;
        let (mine, bobs) = (
            lab.register("root", None).await?,
            lab.register("bob", None).await?,
        );
        let person = lab.call(&mine).await?;
        same("the person", &person.id(), &root.id())?;
        same("the device", &person.device(), &Some(&mine.id))?;
        lab.call(&bobs).await?;

        let host = lab.host();
        let call = async |token: Option<&str>, device: Option<&str>| {
            let request = ApiRequest { token, device };
            lab.identity.device(&host, &request).await.map(drop)
        };
        let wrong = format!("{}.wrong", mine.id.as_str());
        let no = Error::Forbidden("device");
        for (what, device) in [
            ("no device", None),
            ("another secret", Some(wrong.as_str())),
            ("only an id", Some(mine.id.as_str())),
            ("the device of bob", Some(&bobs.credential)),
        ] {
            refused(what, call(Some(&mine.token), device).await, &no)?;
        }
        refused(
            "no token",
            call(None, Some(&mine.credential)).await,
            &Error::SignIn("no token"),
        )?;
        let late = lab.host_at(NOW + 86_400 + 30);
        let request = ApiRequest {
            token: Some(&mine.token),
            device: Some(&mine.credential),
        };
        refused(
            "a token over time",
            lab.identity.device(&late, &request).await.map(drop),
            &Error::SignIn("time"),
        )?;
        let named = async |length: usize| {
            let (name, address) = ("n".repeat(length), lab.address());
            let token = Some(mine.token.as_str());
            let made = lab
                .identity
                .register_device(&host, token, &address, &name, None);
            made.await.map(drop)
        };
        for length in [0, 201] {
            refused(
                "a name",
                named(length).await,
                &Error::Forbidden("device name"),
            )?;
        }
        named(200).await?;
        // A stranger has a good token of the same issuer.
        refused(
            "a stranger",
            lab.register("stranger", None).await.map(drop),
            &Error::Forbidden("not admitted"),
        )?;
    }
    Ok(String::new())
}

async fn an_unused_registration_lasts_300_seconds(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let root = lab.root().await?;
    let (used, unused) = (
        lab.register("root", None).await?,
        lab.register("root", None).await?,
    );
    lab.call(&used).await?;
    let listed = async || -> Result<Vec<_>, Error> {
        let all = lab.identity.devices(&lab.host(), &root).await?;
        let mut all: Vec<_> = all.into_iter().map(|d| (d.id, d.confirm_by)).collect();
        all.sort_by_key(|(_, confirm_by)| *confirm_by);
        Ok(all)
    };
    let devices = lab.identity.devices(&lab.host(), &root).await?;
    let waiting = devices.iter().find(|d| d.id == unused.id);
    let lasts = waiting.and_then(|d| Some(d.confirm_by? - d.created));
    same("milliseconds to the first use", &lasts, &Some(300_000))?;

    let space = lab.opened(root.id().as_str()).await?;
    let row = space.rows(&opened::DEVICE).await?;
    let row = row
        .iter()
        .find(|r| r.text("id") == Ok(unused.id.as_str()))
        .ok_or(Fail::Broken("no device".into()))?;
    let late = Row::new().set("confirm_by", Value::InSeconds(0));
    let key = space.key(&opened::DEVICE, unused.id.as_str());
    space
        .commit(Plan::new().update(key, row.version()?, late))
        .await?;
    refused(
        "a first use too late",
        lab.call(&unused).await.map(drop),
        &Error::Forbidden("device"),
    )?;
    same("devices", &listed().await?, &vec![(used.id.clone(), None)])?;
    lab.call(&used).await?;
    // The next registration takes the row away.
    let next = lab.register("root", None).await?;
    let mut left: Vec<_> = space.rows(&opened::DEVICE).await?;
    left.retain(|r| r.text("id") != Ok(next.id.as_str()));
    same("rows beside the new device", &left.len(), &1)?;
    Ok(String::new())
}

async fn a_person_has_at_most_20_devices(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    let root = lab.root().await?;
    let space = lab.opened(root.id().as_str()).await?;
    let device = |i: usize, confirm_by: Value| {
        let row = Row::new()
            .set("digest", "x")
            .set("name", vec![1])
            .set("created", 0)
            .set("confirm_by", confirm_by);
        Plan::new().insert(space.key(&opened::DEVICE, &format!("old-{i}")), row)
    };
    for i in 0..18 {
        space.commit(device(i, Value::Null)).await?;
    }
    lab.meeting.of(6, &opened::DEVICE);
    let all = join_all((0..6).map(|_| lab.register("root", None))).await;
    let (made, refusals): (Vec<_>, Vec<_>) = all.into_iter().partition(Result::is_ok);
    same("new devices", &made.len(), &2)?;
    for refusal in refusals {
        refused(
            "device 21",
            refusal.map(drop),
            &Error::Forbidden("20 devices"),
        )?;
    }
    // Removing one makes room.
    let gone: Result<Vec<App>, _> = made.into_iter().collect();
    lab.identity
        .remove_device(&lab.host(), &root, &gone?[0].id, false)
        .await?;
    // A registration that nobody used in time takes no place.
    space.commit(device(18, Value::InSeconds(0))).await?;
    lab.register("root", None).await?;
    let full = lab.register("root", None).await.map(drop);
    refused("one more", full, &Error::Forbidden("20 devices"))?;
    Ok("2 of 6 places beside 18 devices".into())
}

async fn without_personal_reading_no_device_joins(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let app = lab.register("root", None).await?;
    lab.call(&app).await?;
    let team = Requested::Team(lab.identity.create_team(&host, &root).await?);
    if let Requested::Team(team) = &team {
        lab.identity
            .set_member(&host, &root, team, root.id(), true)
            .await?;
    }
    lab.allow(&root, &Requested::Personal, NOTES, false).await?;

    refused(
        "a new device",
        lab.register("root", None).await.map(drop),
        &Error::Forbidden("personal reading"),
    )?;
    let person = lab.call(&app).await?;
    lab.open(&person, &team).await?;
    refused(
        "the personal space",
        lab.open(&person, &Requested::Personal).await.map(drop),
        &Error::Forbidden("feature"),
    )?;
    let listed = lab.identity.devices(&host, &root).await?;
    same("devices", &listed.len(), &1)?;
    lab.identity
        .remove_device(&host, &root, &app.id, false)
        .await?;
    refused(
        "the removed device",
        lab.call(&app).await.map(drop),
        &Error::Forbidden("device"),
    )?;
    Ok(String::new())
}

async fn attempts_are_counted_in_the_database(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let root = lab.root().await?;
    // Attempts without any proof, from one address.
    let address = lab.address();
    let guess = async |n: usize| {
        let request = WebRequest {
            assertion: Some("guess"),
            origin: Some(ORIGIN),
            ..WebRequest::default()
        };
        let host = lab.host();
        let guess = |_| lab.identity.open_session(&host, &request, &address, None);
        let all = join_all((0..n).map(guess)).await;
        all.into_iter()
            .filter(|r| !matches!(r, Err(Error::Limited)))
            .count()
    };
    same("attempts of 15", &guess(15).await, &10)?;
    same("one more", &guess(1).await, &0)?;
    lab.minute().await?;
    same("attempts of 12 a minute later", &guess(12).await, &10)?;

    // Sign-ins of one person, each from another address.
    lab.person(&root, "ann").await?;
    let all = join_all((0..12).map(|_| lab.register("ann", None))).await;
    let fine = all.iter().filter(|r| r.is_ok()).count();
    same("registrations beside one sign-in", &fine, &9)?;
    // One that starts over, as the row changed beside it, counts once.
    lab.person(&root, "ben").await?;
    let (devices, sessions) = join(
        join_all((0..5).map(|_| lab.register("ben", None))),
        join_all((0..4).map(|_| lab.sign_in("ben", None))),
    )
    .await;
    let fine = devices.iter().filter(|r| r.is_ok()).count();
    same("registrations beside sessions", &fine, &5)?;
    let fine = sessions.iter().filter(|r| r.is_ok()).count();
    same("sessions beside registrations", &fine, &4)?;

    // Requests of one device. Another one is not held back.
    let (loud, quiet) = (
        lab.register("root", None).await?,
        lab.register("root", None).await?,
    );
    let mut fine = 0;
    for _ in 0..13 {
        let calls = join_all((0..10).map(|_| lab.call(&loud))).await;
        fine += calls.iter().filter(|r| r.is_ok()).count();
    }
    same("requests of 130", &fine, &120)?;
    refused("one more", lab.call(&loud).await, &Error::Limited)?;
    lab.call(&quiet).await?;
    // The same for a web session.
    let (loud, quiet) = (
        lab.sign_in("root", None).await?,
        lab.sign_in("root", None).await?,
    );
    let mut fine = 0;
    for _ in 0..13 {
        let visits = join_all((0..10).map(|_| lab.visit(&loud))).await;
        fine += visits.iter().filter(|r| r.is_ok()).count();
    }
    same("visits of 130", &fine, &120)?;
    refused("one more", lab.visit(&loud).await, &Error::Limited)?;
    lab.visit(&quiet).await?;
    // The company counts the way to the issuer.
    let company = Lab::new(w, Deployment::Company).await?;
    let (host, address) = (company.host(), company.address());
    for i in 0..11 {
        let begun = company
            .identity
            .begin_sign_in(&host, Some(ORIGIN), &address, None)
            .await
            .map(drop);
        if i < 10 {
            begun?;
        } else {
            refused("sign-in 11", begun, &Error::Limited)?;
        }
    }
    Ok("10 sign-ins for an address and a person, 120 requests".into())
}

async fn only_digests_are_stored(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let host = lab.host();
        let browser = lab.sign_in("root", None).await?;
        let root = lab.visit(&browser).await?;
        let address = lab.address();
        let token = lab.app_token("root");
        let app = lab
            .identity
            .register_device(&host, Some(&token), &address, "전화기 one", None)
            .await?;
        let approval = lab.identity.approve(&host, &root).await?;
        let mut secrets = vec![
            lab.subject("root"),
            address,
            token,
            "전화기".into(),
            browser.cookies.split_once('.').unwrap_or_default().1.into(),
            app.credential
                .expose()
                .split_once('.')
                .unwrap_or_default()
                .1
                .into(),
            approval.expose().into(),
            approval.expose().replace('-', ""),
        ];
        let mut shown = format!(
            "{app:?} {approval:?} {root:?} {:?}",
            settings(deployment, "root".into())
        );
        if deployment == Deployment::Personal {
            let recovery = lab.identity.recovery_code(&host, &root, None).await?;
            secrets.extend([recovery.expose().into(), recovery.expose().replace('-', "")]);
            shown += &format!("{recovery:?}");
        } else {
            secrets.push(crate::issuer::CLIENT_SECRET.into());
            let to = lab
                .identity
                .begin_sign_in(&host, Some(ORIGIN), &lab.address(), Some("SECRET-CODE"))
                .await?;
            shown += &format!("{to:?}");
            let cookies = kept(&[to.set_cookie]);
            secrets.push(cookies.split_once('=').unwrap_or_default().1.into());
            secrets.extend(["SECRET-CODE".into(), "SECRETCODE".into()]);
            // The issuer quotes the request in its refusal.
            let back = lab
                .issuer
                .authorize(to.url.expose(), &lab.subject("root"))?;
            let refusal = lab
                .identity
                .finish_sign_in(&host, Some(&cookies), &back.0, "no such code")
                .await;
            refused(
                "a wrong code",
                refusal.as_ref().map(drop).map_err(Clone::clone),
                &Error::SignIn("code"),
            )?;
            shown += &format!("{refusal:?}");
            // One more stays in the database.
            lab.at_issuer("root", Some("SECRET-CODE")).await?;
        }
        let mut stored = String::new();
        for space in ["identity", root.id().as_str()] {
            let space = lab.opened(space).await?;
            for table in opened::ALL.tables {
                for row in space.rows(table).await? {
                    for column in table.key.iter().chain(table.columns) {
                        stored += &match row.get(column.name) {
                            Some(Value::Blob(bytes)) => String::from_utf8_lossy(bytes).into(),
                            value => format!("{value:?}\n"),
                        };
                    }
                }
            }
        }
        same("rows are read", &stored.contains(root.id().as_str()), &true)?;
        for (place, text) in [("the database", &stored), ("the log", &shown)] {
            if let Some(at) = secrets.iter().position(|s| text.contains(s.as_str())) {
                return Err(Fail::Violation(format!("{place} has secret {at}")));
            }
        }
        // The list names the device and has nothing that signs in.
        let listed = lab.identity.devices(&host, &root).await?;
        let names: Vec<_> = listed.iter().map(|d| d.name.as_str()).collect();
        same("names", &names, &vec!["전화기 one"])?;
        let listed = format!("{listed:?}");
        let device = lab.opened(root.id().as_str()).await?;
        let digest = device.rows(&opened::DEVICE).await?[0]
            .text("digest")?
            .to_string();
        let leaks = secrets[5..]
            .iter()
            .chain([&digest])
            .any(|s| listed.contains(s.as_str()));
        same("a secret in the list", &leaks, &false)?;
    }
    Ok(String::new())
}

async fn the_sweep_takes_only_what_is_over(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    lab.sign_in("root", None).await?;
    let root = lab.root().await?;
    let used = lab.register("root", None).await?;
    lab.call(&used).await?;
    let unused = lab.register("root", None).await?;
    lab.at_issuer("root", None).await?;
    let (space, shared) = (
        lab.opened(root.id().as_str()).await?,
        lab.opened("identity").await?,
    );
    // Leftovers of other cases go first.
    while sweep(w.store, 1000).await? > 0 {}
    let count = async || -> Result<[usize; 4], Fail> {
        Ok([
            space.rows(&opened::SESSION).await?.len(),
            space.rows(&opened::DEVICE).await?.len(),
            shared.rows(&opened::FLOW).await?.len(),
            shared.rows(&opened::WINDOW).await?.len(),
        ])
    };
    let before = count().await?;
    same("sessions and devices", &[before[0], before[1]], &[2, 2])?;
    // Every flow and window, one session and one registration end.
    shared.set(&opened::FLOW, &over()).await?;
    lab.minute().await?;
    let sessions = space.rows(&opened::SESSION).await?;
    let key = space.key(&opened::SESSION, sessions[0].text("digest")?);
    space
        .commit(Plan::new().update(key, sessions[0].version()?, over()))
        .await?;
    let key = space.key(&opened::DEVICE, unused.id.as_str());
    let late = Row::new().set("confirm_by", Value::InSeconds(0));
    space.commit(Plan::new().update(key, 1, late)).await?;
    let mut swept = 0;
    loop {
        match sweep(w.store, 1000).await? {
            0 => break,
            n => swept += n,
        }
    }
    same("what is left", &count().await?, &[1, 1, 0, 0])?;
    let windows = before[3];
    if swept < 2 + before[2] + windows {
        return Err(Fail::Violation(format!("swept {swept}")));
    }
    lab.call(&used).await?;
    Ok(format!("{swept} rows"))
}

/// Two requests of one browser are let in. The report changes the row of their session, and the
/// sign-out read it before.
async fn a_sign_out_beside_a_loss_report_ends_the_session(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let (host, browser) = (lab.host(), lab.sign_in("root", None).await?);
        let lost = lab.register("root", None).await?;
        let (reports, leaves) = (lab.visit(&browser).await?, lab.visit(&browser).await?);
        lab.identity
            .remove_device(&host, &reports, &lost.id, true)
            .await?;
        lab.identity.sign_out(&host, &leaves).await?;
        refused(
            "the session",
            lab.visit(&browser).await.map(drop),
            &Error::SignIn("session"),
        )?;
        // Nothing is left to end.
        lab.identity.sign_out(&host, &leaves).await?;
    }
    Ok(String::new())
}
