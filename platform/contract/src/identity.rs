//! People, their rights and their audit.
use crate::fixture::{
    DIARY, DOCUMENT, FAKE_SOURCE, GRANT, LIST, NOTES, SOURCE, SOURCES, TASK, note, opened,
};
use crate::issuer::Deployment;
use crate::lab::{Lab, edit};
use crate::publication::{claim, expire, head, put};
use crate::world::{Case, Check, Fail, Fault, Faulty, World, case, conflict, refused, same};
use futures_util::future::{join, join_all};
use platform_identity::{
    Access, Body, Change, Error, Host, Id, Intent, Person, Position, Published, Publisher,
    Requested,
};
use platform_store::{
    Guard, Key, Keyed, Plan, Row, StoreError, Value,
    staged::{Query, What},
};

pub fn cases() -> Vec<Case> {
    vec![
        case!(the_first_administrator_comes_from_the_configuration),
        case!(only_an_administrator_changes_others),
        case!(a_disabled_person_is_out_everywhere),
        case!(a_right_that_ends_after_the_read_stops_the_commit, without "access"),
        case!(a_person_reads_only_as_themselves),
        case!(an_edit_and_its_audit_entry_are_one_commit),
        case!(parallel_edits_all_reach_the_audit, without "audit"),
        case!(a_changed_audit_stops_reading_and_writing),
        case!(a_team_source_does_not_depend_on_who_added_it),
        case!(the_space_of_a_person_is_no_team),
        case!(a_publication_of_a_person_is_audited_and_happens_once),
        case!(a_person_lists_only_items_they_may_read),
        case!(a_device_changes_nothing_about_sign_in),
        case!(an_entry_from_an_older_copy_breaks_the_chain),
    ]
}
const REVOKED: Error = Error::Forbidden("access");

fn words(text: &str) -> Row {
    Row::new().set("text", text)
}
async fn text(access: &Access<'_>, id: &str) -> Result<Option<String>, Fail> {
    let row = access.one(Keyed::one(note(access, id))).await?;
    Ok(row.map(|r| r.text("text").map(String::from)).transpose()?)
}
fn team(id: &Id) -> Requested {
    Requested::Team(id.clone())
}

async fn the_first_administrator_comes_from_the_configuration(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        // The first visitor is somebody else.
        let no = Error::Forbidden("not admitted");
        refused("a visitor", lab.sign_in("eve", None).await.map(drop), &no)?;
        refused("an app", lab.register("eve", None).await.map(drop), &no)?;
        lab.meeting.of(4, &opened::SUBJECT);
        let all = join_all((0..4).map(|_| lab.sign_in("root", None))).await;
        let mut ids = Vec::new();
        for browser in all {
            ids.push(browser?.person);
        }
        ids.dedup();
        same("administrators", &ids.len(), &1)?;
        // Another issuer could reuse the subject.
        let other = match deployment {
            Deployment::Personal => Deployment::Company,
            Deployment::Company => Deployment::Personal,
        };
        let other = Lab::new(w, other).await?.sign_in("root", None).await?;
        same(
            "one person at two issuers",
            &(other.person == ids[0]),
            &false,
        )?;
    }
    Ok("4 first sign-ins, one person".into())
}

async fn only_an_administrator_changes_others(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let (browser, ann) = lab.person(&root, "ann").await?;
    let group = lab.identity.create_team(&host, &root).await?;
    let app = lab.register("root", None).await?;
    let phone = lab.call(&app).await?;
    let identity = &lab.identity;
    for (who, why) in [(&ann, "administrator"), (&phone, "session")] {
        let no = Error::Forbidden(why);
        let admitted = identity.admit(&host, who, &lab.subject("eve")).await;
        refused("admit", admitted, &no)?;
        let disabled = identity.set_active(&host, who, ann.id(), false).await;
        refused("disable", disabled, &no)?;
        let raised = identity.set_administrator(&host, who, ann.id(), true).await;
        refused("raise", raised, &no)?;
        refused("a team", identity.create_team(&host, who).await, &no)?;
        let joined = identity
            .set_member(&host, who, &group, ann.id(), true)
            .await;
        refused("join", joined, &no)?;
        let allowed = lab.allow(who, &team(&group), NOTES, true).await;
        refused("allow", allowed, &no)?;
        let code = identity.approve_for(&host, who, ann.id()).await;
        refused("a code", code, &no)?;
    }
    let own = Error::Forbidden("own account");
    let disabled = identity.set_active(&host, &root, root.id(), false).await;
    refused("the last administrator", disabled, &own)?;
    let lowered = identity
        .set_administrator(&host, &root, root.id(), false)
        .await;
    refused("the last administrator", lowered, &own)?;
    let code = identity.approve_for(&host, &root, root.id()).await;
    refused("a code for oneself", code, &own)?;
    refused(
        "a second admission",
        identity.admit(&host, &root, &lab.subject("ann")).await,
        &conflict("absent"),
    )?;
    refused(
        "a team without being a member",
        lab.open(&ann, &team(&group)).await.map(drop),
        &Error::Forbidden("team"),
    )?;
    refused(
        "a person as a team",
        lab.open(&root, &team(ann.id())).await.map(drop),
        &Error::Forbidden("team"),
    )?;

    // A second administrator can help the first, until the first takes the right back.
    identity
        .set_administrator(&host, &root, ann.id(), true)
        .await?;
    let second = lab.visit(&browser).await?;
    identity.approve_for(&host, &second, root.id()).await?;
    let root = lab.sign_in("root", None).await;
    refused(
        "the first without the code",
        root.map(drop),
        &Error::Forbidden("approval"),
    )?;
    let code = identity.approve_for(&host, &second, phone.id()).await?;
    let root = lab
        .visit(&lab.sign_in("root", Some(code.expose())).await?)
        .await?;
    identity
        .set_administrator(&host, &root, ann.id(), false)
        .await?;
    let late = identity.create_team(&host, &second).await;
    refused("a right that ended", late, &REVOKED)?;
    Ok(String::new())
}

async fn a_disabled_person_is_out_everywhere(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let (host, root) = (lab.host(), lab.root().await?);
        let (browser, ann) = lab.person(&root, "ann").await?;
        let app = lab.register("ann", None).await?;
        lab.call(&app).await?;
        lab.identity
            .set_active(&host, &root, ann.id(), false)
            .await?;
        let no = Error::Forbidden("person");
        refused("a session", lab.visit(&browser).await.map(drop), &no)?;
        refused("a device", lab.call(&app).await.map(drop), &no)?;
        refused(
            "a new session",
            lab.sign_in("ann", None).await.map(drop),
            &no,
        )?;
        refused(
            "a new device",
            lab.register("ann", None).await.map(drop),
            &no,
        )?;
        let open = lab.open(&ann, &Requested::Personal).await;
        refused("an open request", open.map(drop), &REVOKED)?;
        refused("a code", lab.identity.approve(&host, &ann).await, &REVOKED)?;
        lab.identity
            .set_active(&host, &root, ann.id(), true)
            .await?;
        lab.call(&app).await?;
    }
    Ok(String::new())
}

/// How a right ends while an edit is on its way.
#[derive(Clone, Copy, Debug)]
enum End {
    SignOut,
    SessionOver,
    LossReported,
    DeviceRemoved,
    PersonDisabled,
    MemberRemoved,
    FeatureWithdrawn,
}
async fn a_right_that_ends_after_the_read_stops_the_commit(w: &World<'_>) -> Check {
    let all = [
        End::SignOut,
        End::SessionOver,
        End::LossReported,
        End::DeviceRemoved,
        End::PersonDisabled,
        End::MemberRemoved,
        End::FeatureWithdrawn,
    ];
    for (i, end) in all.into_iter().enumerate() {
        let lab = Lab::new(w, Deployment::BOTH[i % 2]).await?;
        let (host, root) = (lab.host(), lab.root().await?);
        let name = format!("ann{i}");
        let (_, ann) = lab.person(&root, &name).await?;
        let group = lab.identity.create_team(&host, &root).await?;
        lab.identity
            .set_member(&host, &root, &group, ann.id(), true)
            .await?;
        let other = lab.visit(&lab.sign_in(&name, None).await?).await?;
        let app = lab.register(&name, None).await?;
        let phone = lab.call(&app).await?;
        let who = match end {
            End::SignOut | End::SessionOver | End::LossReported => &ann,
            _ => &phone,
        };
        let space = match end {
            End::MemberRemoved | End::FeatureWithdrawn => team(&group),
            _ => Requested::Personal,
        };
        let access = lab.open(who, &space).await?;
        let plan = |text| Plan::new().insert(note(&access, text), words(text));
        edit(&access, plan("before"), "before").await?;
        same(
            "the note",
            &text(&access, "before").await?,
            &Some("before".into()),
        )?;

        let identity = &lab.identity;
        match end {
            End::SignOut => drop(identity.sign_out(&host, &ann).await?),
            End::SessionOver => {
                let over = Row::new().set("until", Value::InSeconds(0));
                let rows = lab.opened(ann.id().as_str()).await?;
                rows.set(&opened::SESSION, &over).await?;
            }
            End::LossReported => identity.remove_device(&host, &other, &app.id, true).await?,
            End::DeviceRemoved => identity.remove_device(&host, &ann, &app.id, false).await?,
            End::PersonDisabled => identity.set_active(&host, &root, ann.id(), false).await?,
            End::MemberRemoved => {
                identity
                    .set_member(&host, &root, &group, ann.id(), false)
                    .await?;
            }
            End::FeatureWithdrawn => lab.allow(&root, &space, NOTES, false).await?,
        }
        let what = format!("{end:?}");
        refused(&what, edit(&access, plan("after"), "after").await, &REVOKED)?;
        same(&what, &text(&access, "after").await?, &None)?;
        let again = lab.open(who, &space).await;
        if again.is_ok() {
            return Err(Fail::Violation(format!("{what}: the next page opens")));
        }
    }
    Ok(format!("{} ways", all.len()))
}

async fn a_person_reads_only_as_themselves(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let group = lab.identity.create_team(&host, &root).await?;
    let (_, ann) = lab.person(&root, "ann").await?;
    for person in [&root, &ann] {
        lab.identity
            .set_member(&host, &root, &group, person.id(), true)
            .await?;
    }
    let (mine, anns) = (
        lab.open(&root, &team(&group)).await?,
        lab.open(&ann, &team(&group)).await?,
    );
    let document = Key::new(&DOCUMENT, mine.space(), ["d"]);
    let listed = Key::new(&LIST, mine.space(), ["only-ann", ann.id().as_str()]);
    let plan = Plan::new()
        .insert(listed, Row::new())
        .insert(document.clone(), words("x").set("readers", "only-ann"));
    edit(&mine, plan, "r").await?;

    let read = |who: &Person| Keyed::one(document.clone()).readable_by(who.id().as_str());
    same("ann", &anns.read(vec![read(&ann)]).await?[0].len(), &1)?;
    same("root", &mine.read(vec![read(&root)]).await?[0].len(), &0)?;
    let no = Error::Forbidden("reader");
    refused("a read as ann", mine.read(vec![read(&ann)]).await, &no)?;
    let quote = |who: &Person| {
        let guard = Guard::Reader(document.clone(), who.id().as_str().into());
        Plan::new()
            .guard(guard)
            .insert(note(&mine, "quote"), words("x"))
    };
    refused("a guard as ann", edit(&mine, quote(&ann), "a").await, &no)?;
    refused(
        "a guard as oneself",
        edit(&mine, quote(&root), "b").await,
        &conflict("reader"),
    )?;
    edit(&anns, quote(&ann), "c").await?;
    let sources = lab
        .identity
        .open(&host, &root, &team(&group), SOURCES)
        .await?;
    let page = |reader: Option<&Person>| Query {
        collection: &SOURCE,
        space: mine.space().clone(),
        source: "s".into(),
        reader: reader.map(|p| p.id().as_str().into()),
        what: What::Page {
            generation: 0,
            after: String::new(),
            limit: 1,
        },
    };
    for reader in [Some(&ann), None] {
        refused("a page as ann", sources.staged(page(reader)).await, &no)?;
    }
    Ok("rows, guards and staged pages".into())
}

async fn an_edit_and_its_audit_entry_are_one_commit(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let access = lab.open(&root, &Requested::Personal).await?;
    let plan = |id: &str| Plan::new().insert(note(&access, id), words(id));
    let log = async || -> Result<Vec<(i64, String)>, Error> {
        let history = access.audit(0, 100).await?;
        let entries = history.entries.into_iter();
        Ok(entries.map(|e| (e.sequence, e.action)).collect())
    };
    let one = vec![(1, "edit".to_string())];
    edit(&access, plan("a"), "one").await?;
    same("the audit", &log().await?, &one)?;
    let actor = access.audit(0, 1).await?.entries[0].actor.clone();
    same("who", &actor, &format!("person:{}", root.id().as_str()))?;

    // An edit that fails, one that arrives twice, and one that names no request.
    refused(
        "a stale edit",
        edit(
            &access,
            plan("b").update(note(&access, "a"), 7, words("x")),
            "two",
        )
        .await,
        &conflict("version"),
    )?;
    same("a part of it", &text(&access, "b").await?, &None)?;
    same(
        "a repetition",
        &edit(&access, plan("a"), "one").await?.replayed,
        &true,
    )?;
    refused(
        "a step",
        access.commit(plan("c"), Intent::Step).await,
        &Error::Forbidden("a commit without a request"),
    )?;
    same("the audit", &log().await?, &one)?;

    // The reply of a commit is lost, and the next delivery finds both parts.
    let faulty = Faulty::new(w.store);
    let host = Host {
        db: &faulty,
        ..host
    };
    let lossy = lab
        .identity
        .open(&host, &root, &Requested::Personal, NOTES)
        .await?;
    faulty.plan([Fault::Lose]);
    same(
        "a lost reply",
        &edit(&lossy, plan("d"), "three").await?.replayed,
        &true,
    )?;
    // The commit never arrives.
    faulty.plan([Fault::Refuse]);
    let unavailable = Error::Store(StoreError::Unavailable("offline".into()));
    refused(
        "no database",
        edit(&lossy, plan("e"), "four").await,
        &unavailable,
    )?;
    same(
        "the audit",
        &log().await?,
        &vec![(1, "edit".into()), (2, "edit".into())],
    )?;

    // Each feature reads its own entries.
    let sources = lab
        .identity
        .open(&lab.host(), &root, &Requested::Personal, SOURCES)
        .await?;
    let theirs = sources.audit(0, 100).await?;
    same("entries of another feature", &theirs.entries, &vec![])?;
    Ok(String::new())
}

async fn parallel_edits_all_reach_the_audit(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    let root = lab.root().await?;
    let access = lab.open(&root, &Requested::Personal).await?;
    let save = async |i: usize| {
        let id = format!("n{i:02}");
        edit(
            &access,
            Plan::new().insert(note(&access, &id), words(&id)),
            &id,
        )
        .await
    };
    for saved in join_all((0..12).map(save)).await {
        if let Err(error) = saved {
            return Err(Fail::Violation(format!("an edit was lost: {error}")));
        }
    }
    let (mut after, mut numbers) = (0, Vec::new());
    loop {
        let page = access.audit(after, 5).await?;
        numbers.extend(page.entries.iter().map(|e| e.sequence));
        match page.next {
            Some(next) => after = next,
            None => break,
        }
    }
    same("entries", &numbers, &(1..=12).collect())?;
    Ok("12 edits of different notes, pages of 5".into())
}

async fn a_changed_audit_stops_reading_and_writing(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let root = lab.root().await?;
    let access = lab.open(&root, &Requested::Personal).await?;
    for id in ["a", "b", "c"] {
        edit(
            &access,
            Plan::new().insert(note(&access, id), words(id)),
            id,
        )
        .await?;
    }
    let space = lab.opened(root.id().as_str()).await?;
    let entry = |n: i64| Key::new(&opened::AUDIT, access.space(), [n]);
    let rows = space.rows(&opened::AUDIT).await?;
    let heads = space.rows(&opened::AUDIT_HEAD).await?;
    let sealed = |row: &Row| row.blob("sealed").map(<[u8]>::to_vec);
    let (second, third) = (sealed(&rows[1])?, sealed(&rows[2])?);
    let mut changed = third.clone();
    changed[20] ^= 1;
    let set = |key: Key, version, bytes: &Vec<u8>| {
        Plan::new().update(key, version, Row::new().set("sealed", bytes.clone()))
    };
    let stopped = async |what: &str| -> Result<(), Fail> {
        let read = access.audit(0, 100).await.map(|h| h.entries.len());
        refused(what, read, &Error::Tampered)?;
        let plan = Plan::new().insert(note(&access, "late"), words("late"));
        refused(what, edit(&access, plan, "late").await, &Error::Tampered)?;
        same(what, &text(&access, "late").await?, &None)
    };
    space.commit(set(entry(3), 1, &changed)).await?;
    stopped("a changed last entry").await?;
    space.commit(set(entry(3), 2, &second)).await?;
    stopped("an older entry in its place").await?;
    space.commit(Plan::new().delete(entry(3), 3)).await?;
    stopped("a missing last entry").await?;
    let head = space.key(&opened::AUDIT_HEAD, "head");
    let version = heads[0].version()?;
    space
        .commit(Plan::new().delete(head.clone(), version))
        .await?;
    stopped("a missing head").await?;

    // Put back as it was, it works again. An entry in the middle shows when it is read.
    let row = |bytes: &Vec<u8>| Row::new().set("sealed", bytes.clone());
    let back = Plan::new()
        .insert(entry(3), row(&third))
        .insert(head.clone(), row(&sealed(&heads[0])?));
    space.commit(back).await?;
    for at in 1..version {
        let same = set(head.clone(), at, &sealed(&heads[0])?);
        space.commit(same).await?;
    }
    same("entries", &access.audit(0, 100).await?.entries.len(), &3)?;
    space.commit(Plan::new().delete(entry(2), 1)).await?;
    refused(
        "a missing entry",
        access.audit(0, 100).await.map(|h| h.entries.len()),
        &Error::Tampered,
    )?;
    Ok(String::new())
}

async fn a_team_source_does_not_depend_on_who_added_it(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let (_, ann) = lab.person(&root, "ann").await?;
    let group = lab.identity.create_team(&host, &root).await?;
    lab.identity
        .set_member(&host, &root, &group, ann.id(), true)
        .await?;
    let access = lab
        .identity
        .open(&host, &ann, &team(&group), SOURCES)
        .await?;
    let connector = Key::new(&GRANT, access.space(), ["calendar"]);
    edit(
        &access,
        Plan::new().insert(connector.clone(), Row::new()),
        "connect",
    )
    .await?;
    let job = crate::fixture::rights(w.store, access.space(), "calendar", &TASK).await?;
    let open = async || job.open_source(w.store, &GRANT, SOURCES).await;
    let refresh = async |source: &Access<'_>| {
        // Sources write no notes, so the guard of the connector stands for the refresh.
        let plan = Plan::new().guard(Guard::Version(connector.clone(), 1));
        source.commit(plan, Intent::Step).await.map(drop)
    };
    let source = open().await?;
    refresh(&source).await?;
    let person = lab
        .identity
        .set_member(&host, &root, &group, ann.id(), false);
    person.await?;
    lab.identity
        .set_active(&host, &root, ann.id(), false)
        .await?;
    refresh(&source).await?;

    // The feature goes and comes back, which needs a new look.
    lab.allow(&root, &team(&group), SOURCES, false).await?;
    refused("without the feature", refresh(&source).await, &REVOKED)?;
    let no = Error::Forbidden("source");
    refused("without the feature", open().await.map(drop), &no)?;
    lab.allow(&root, &team(&group), SOURCES, true).await?;
    refused("the old look", refresh(&source).await, &REVOKED)?;
    let source = open().await?;
    refresh(&source).await?;
    // The connector is replaced.
    let admin = job.open(w.store, SOURCES);
    let plan = Plan::new().update(connector.clone(), 1, Row::new());
    admin.commit(plan, Intent::Step).await?;
    refused("another connector", refresh(&source).await, &REVOKED)?;
    admin
        .commit(Plan::new().delete(connector.clone(), 2), Intent::Step)
        .await?;
    refused("no connector", open().await.map(drop), &no)?;
    refused(
        "a table that is no part of the task",
        job.open_source(w.store, &opened::DEVICE, SOURCES)
            .await
            .map(drop),
        &Error::Forbidden("table"),
    )?;

    // A source of one person stops with that person.
    let (_, bob) = lab.person(&root, "bob").await?;
    let access = lab
        .identity
        .open(&host, &bob, &Requested::Personal, SOURCES)
        .await?;
    let connector = Key::new(&GRANT, access.space(), ["mail"]);
    edit(&access, Plan::new().insert(connector, Row::new()), "mail").await?;
    let job = crate::fixture::rights(w.store, access.space(), "mail", &TASK).await?;
    let source = job.open_source(w.store, &GRANT, SOURCES).await?;
    source.commit(Plan::new(), Intent::Step).await?;
    lab.identity
        .set_active(&host, &root, bob.id(), false)
        .await?;
    refused(
        "a source of a disabled person",
        source.commit(Plan::new(), Intent::Step).await,
        &REVOKED,
    )?;
    Ok(String::new())
}

/// Both have a data key and policies, and only the row of a team makes one.
async fn the_space_of_a_person_is_no_team(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let (_, bob) = lab.person(&root, "bob").await?;
    lab.allow(&bob, &Requested::Personal, NOTES, false).await?;
    let nobody = Id::parse("nobody")?;
    for id in [bob.id(), root.id(), &nobody] {
        for allowed in [true, false] {
            refused(
                "a right by the administrator",
                lab.allow(&root, &team(id), NOTES, allowed).await,
                &Error::Forbidden("team"),
            )?;
        }
        let joined = lab.identity.set_member(&host, &root, id, root.id(), true);
        refused(
            "a member",
            joined.await,
            &Error::Forbidden("team or person"),
        )?;
        refused(
            "an access",
            lab.open(&root, &team(id)).await.map(drop),
            &Error::Forbidden("team"),
        )?;
    }
    refused(
        "a device after the choice of bob",
        lab.register("bob", None).await.map(drop),
        &Error::Forbidden("personal reading"),
    )?;
    let group = lab.identity.create_team(&host, &root).await?;
    lab.allow(&root, &team(&group), NOTES, false).await?;
    Ok(String::new())
}

async fn a_publication_of_a_person_is_audited_and_happens_once(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    let (host, browser) = (lab.host(), lab.sign_in("root", None).await?);
    let root = lab.visit(&browser).await?;
    let own = &Requested::Personal;
    let faulty = Faulty::new(w.store);
    let lossy = Host {
        db: &faulty,
        ..host
    };
    let access = lab.identity.open(&lossy, &root, own, SOURCES).await?;
    let request = |id: &str, digest: &str| Intent::Request {
        id: id.into(),
        digest: digest.into(),
        action: "upload",
    };
    // All of an upload but its last step.
    let staged = async || -> Result<Position, Fail> {
        let mut publisher = claim(w.entropy, &access).await?;
        while publisher.undo().await? {}
        publisher.begin().await?;
        publisher.push(put("a", "1")).await?;
        publisher.flush().await?;
        let at = publisher.position().cloned();
        at.ok_or(Fail::Broken("a change is owed".into()))
    };
    let publish = async |at: &Position, intent: Intent| {
        let publisher = Publisher::resume(&access, &SOURCE, "s", 600, vec![], at.clone());
        publisher.publish_request(None, intent).await
    };
    // The visible generation, and the entries and receipts that there are.
    let state = async |what: &str, generation: i64, entries: usize| -> Result<(), Fail> {
        same(what, &head(&access).await?, &generation)?;
        let log = access.audit(0, 100).await?.entries;
        let uploads = log.iter().filter(|e| e.action == "upload").count();
        same(what, &(uploads, log.len()), &(entries, entries))
    };
    let first = |generation| Published {
        generation,
        replayed: false,
    };
    let again = |generation| Published {
        generation,
        replayed: true,
    };

    let at = staged().await?;
    state("only staged", 0, 0).await?;
    let no = Error::Forbidden("a commit without a request");
    let publisher = Publisher::resume(&access, &SOURCE, "s", 600, vec![], at.clone());
    refused("without a request", publisher.publish(None).await, &no)?;
    refused("as a step", publish(&at, Intent::Step).await, &no)?;
    state("after the refusals", 0, 0).await?;

    // The publisher of somebody else's tables or guards.
    for (what, collection, guards, no) in [
        ("tables", &FAKE_SOURCE, vec![], "table"),
        (
            "a guard",
            &SOURCE,
            vec![Guard::Absent(Key::new(&DIARY, access.space(), ["x"]))],
            "feature",
        ),
    ] {
        let publisher = Publisher::resume(&access, collection, "s", 600, guards, at.clone());
        let done = publisher.publish_request(None, request("r0", "x")).await;
        refused(what, done, &Error::Forbidden(no))?;
    }

    // Two deliveries at once, and a third one.
    let (a, b) = join(
        publish(&at, request("r1", "x")),
        publish(&at, request("r1", "x")),
    )
    .await;
    let mut both = [a?, b?];
    both.sort_by_key(|p| p.replayed);
    same("two deliveries", &both, &[first(1), again(1)])?;
    let third = publish(&at, request("r1", "x")).await?;
    same("a third delivery", &third, &again(1))?;
    state("one publication", 1, 1).await?;
    refused(
        "the id with another content",
        publish(&at, request("r1", "y")).await,
        &Error::RequestReused,
    )?;

    // The client starts over and sends everything again.
    let at = staged().await?;
    let whole = publish(&at, request("r1", "x")).await?;
    same("the whole upload again", &whole, &again(1))?;
    state("still one publication", 1, 1).await?;
    expire(w, access.space(), "s").await?;

    // The reply is lost, with and without the next read.
    let at = staged().await?;
    faulty.plan([Fault::Lose]);
    let lost = publish(&at, request("r2", "x")).await?;
    same("a lost reply", &lost, &again(2))?;
    let at = staged().await?;
    faulty.plan([Fault::Cut]);
    refused(
        "no reply at all",
        publish(&at, request("r3", "x")).await,
        &Error::Store(StoreError::Unknown),
    )?;
    let found = publish(&at, request("r3", "x")).await?;
    same("the next delivery", &found, &again(3))?;
    state("three publications", 3, 3).await?;

    // Another request for a generation that is out already changes nothing.
    refused(
        "a request that publishes nothing",
        publish(&at, request("r4", "x")).await,
        &conflict("lease"),
    )?;
    // The id of an edit is no publication.
    access.commit(Plan::new(), request("edit", "x")).await?;
    refused(
        "the id of an edit",
        publish(&at, request("edit", "x")).await,
        &Error::RequestReused,
    )?;
    let at = staged().await?;
    lab.identity.sign_out(&host, &root).await?;
    refused("after", publish(&at, request("r5", "x")).await, &REVOKED)?;
    state("after the sign-out", 3, 4).await?;
    Ok("3 publications".into())
}

/// Rows that are staged, marked or dead have readers too. A source of the team writes them.
async fn a_person_lists_only_items_they_may_read(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let (_, ann) = lab.person(&root, "ann").await?;
    let group = lab.identity.create_team(&host, &root).await?;
    lab.identity
        .set_member(&host, &root, &group, ann.id(), true)
        .await?;
    let access = lab
        .identity
        .open(&host, &ann, &team(&group), SOURCES)
        .await?;
    let job = w.rights(access.space()).await?;
    let source = job.open(w.store, SOURCES);
    let listed = Key::new(&LIST, access.space(), ["anns", ann.id().as_str()]);
    let plan = Plan::new().insert(listed, Row::new());
    source.commit(plan, Intent::Step).await?;
    let item = |key: &str, readers: Option<&str>| Change::Put {
        key: key.into(),
        digest: key.into(),
        readers: readers.map(Into::into),
        size: 1,
        body: Body::Whole(vec![1]),
    };
    let items = |n: i64| {
        [
            item(&format!("anns-{n}"), Some("anns")),
            item(&format!("nobodys-{n}"), None),
            item(&format!("others-{n}"), Some("others")),
        ]
    };
    let list = async |what: &What, reader: Option<&Person>| {
        let query = Query {
            collection: &SOURCE,
            space: access.space().clone(),
            source: "s".into(),
            reader: reader.map(|p| p.id().as_str().into()),
            what: what.clone(),
        };
        let rows = access.staged(query).await?;
        let keys = rows.iter().map(|r| r.text("item_key").map(String::from));
        Ok::<_, Error>(keys.collect::<Result<Vec<_>, _>>()?)
    };
    let only = async |what: What, want: &str| -> Result<(), Fail> {
        for reader in [None, Some(&root)] {
            let asked = list(&what, reader).await;
            refused("not as ann", asked, &Error::Forbidden("reader"))?;
        }
        let seen = list(&what, Some(&ann)).await?;
        same(&format!("{what:?}"), &seen, &vec![want.to_string()])
    };

    let limit = 10;
    let mut first = claim(w.entropy, &source).await?;
    first.begin().await?;
    for change in items(1) {
        first.push(change).await?;
    }
    first.publish(None).await?;
    let mut second = claim(w.entropy, &source).await?;
    second.begin().await?;
    for change in items(2) {
        second.push(change).await?;
    }
    for name in ["anns-1", "nobodys-1", "others-1"] {
        second.push(Change::Remove(name.into())).await?;
    }
    second.flush().await?;
    let generation = 2;
    only(What::Staged { generation, limit }, "anns-2").await?;
    only(What::Marked { generation, limit }, "anns-1").await?;
    second.publish(None).await?;
    let mut third = claim(w.entropy, &source).await?;
    third.raise_floor(2).await?;
    only(What::Dead { limit }, "anns-1").await?;

    // Her own publisher still clears away what it must not show.
    third.begin().await?;
    for change in items(3) {
        third.push(change).await?;
    }
    third.push(Change::Remove("others-2".into())).await?;
    third.flush().await?;
    expire(w, access.space(), "s").await?;
    let mut anns = claim(w.entropy, &access).await?;
    while anns.undo().await? {}
    while anns.sweep().await? {}
    let left = list(&What::Dead { limit }, Some(&ann)).await?;
    same("dead rows", &left, &vec![])?;
    Ok("staged, marked and dead".into())
}

/// It can be lost, so only a web session lists devices, makes codes and changes rights.
async fn a_device_changes_nothing_about_sign_in(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let (host, root) = (lab.host(), lab.root().await?);
    let app = lab.register("root", None).await?;
    let phone = lab.call(&app).await?;
    let no = Error::Forbidden("session");
    let (identity, own) = (&lab.identity, &Requested::Personal);
    refused("the list", identity.devices(&host, &phone).await, &no)?;
    refused("an approval", identity.approve(&host, &phone).await, &no)?;
    let code = identity.recovery_code(&host, &phone, None).await;
    refused("a recovery code", code, &no)?;
    let removed = identity.remove_device(&host, &phone, &app.id, false).await;
    refused("a removal", removed, &no)?;
    let allowed = lab.allow(&phone, own, NOTES, true).await;
    refused("a right", allowed, &no)?;
    let stopped = identity.stop_approvals(&host, &phone).await;
    refused("an end of the approvals", stopped, &no)?;
    let out = identity.sign_out(&host, &phone).await;
    refused("a sign-out", out, &no)?;
    // The same calls work in a session.
    lab.allow(&root, own, NOTES, true).await?;
    identity.approve(&host, &root).await?;
    identity.stop_approvals(&host, &root).await?;
    same("devices", &identity.devices(&host, &root).await?.len(), &1)?;
    Ok(String::new())
}

/// Somebody with the database puts an old copy back, lets people go on, and then mixes an entry of
/// the first history into the second one. It opens, and its number is right.
async fn an_entry_from_an_older_copy_breaks_the_chain(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Personal).await?;
    let root = lab.root().await?;
    let access = lab.open(&root, &Requested::Personal).await?;
    let save = async |id: &str| {
        let plan = Plan::new().insert(note(&access, id), words(id));
        edit(&access, plan, id).await.map(drop)
    };
    let space = lab.opened(root.id().as_str()).await?;
    let entry = |n: i64| Key::new(&opened::AUDIT, access.space(), [n]);
    let head = space.key(&opened::AUDIT_HEAD, "head");
    let sealed = |row: &Row| {
        let bytes = row.blob("sealed").map(<[u8]>::to_vec);
        bytes.map(|bytes| Row::new().set("sealed", bytes))
    };

    save("a").await?;
    let old = space.rows(&opened::AUDIT_HEAD).await?.remove(0);
    save("b").await?;
    let first = space.rows(&opened::AUDIT).await?.remove(1);
    // The old copy: the head as it was, at its version, and no second entry.
    let now = space.rows(&opened::AUDIT_HEAD).await?.remove(0);
    let back = Plan::new()
        .delete(entry(2), 1)
        .delete(head.clone(), now.version()?);
    space.commit(back).await?;
    let back = Plan::new().insert(head.clone(), sealed(&old)?);
    space.commit(back).await?;
    for at in 1..old.version()? {
        let same = Plan::new().update(head.clone(), at, sealed(&old)?);
        space.commit(same).await?;
    }
    save("c").await?;
    save("d").await?;
    same("entries", &access.audit(0, 100).await?.entries.len(), &3)?;

    let mixed = Plan::new().update(entry(2), 1, sealed(&first)?);
    space.commit(mixed).await?;
    refused(
        "two histories in one",
        access.audit(0, 100).await.map(|h| h.entries.len()),
        &Error::Tampered,
    )?;
    Ok(String::new())
}
