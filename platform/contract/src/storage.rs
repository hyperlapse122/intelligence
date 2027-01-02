use crate::fixture::{
    DIARY, DOCUMENT, FAKE_DOCUMENT, FAKE_SOURCE, GRANT, LINE, LIST, MAIL, NOTE, NOTES, RETIRED,
    SOURCE, SOURCES, TASK, note,
};
use crate::world::{Case, Check, Fail, Fault, Faulty, World, case, conflict, refused, same};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use futures_util::future::join_all;
use platform_identity::{Access, Body, Change, Error, Intent, Publisher, jobs};
use platform_store::{
    Guard, Key, Keyed, Plan, Row, Space, StoreError, Value, limits,
    staged::{Query, What},
};
use platform_vault::Keyring;

pub fn cases() -> Vec<Case> {
    vec![
        case!(everything_outside_the_access_is_refused),
        case!(a_document_needs_its_access_list),
        case!(fifty_parallel_saves_have_one_winner, without "version"),
        case!(parallel_first_edits_both_survive),
        case!(a_right_that_ends_before_the_commit_stops_it, without "access"),
        case!(a_reader_removed_before_the_commit_stops_it, without "reader"),
        case!(an_absent_row_stays_absent, without "absent"),
        case!(a_time_limit_is_checked_by_the_database, without "before"),
        case!(only_database_time_ends_a_lease, without "expired"),
        case!(one_worker_claims_a_job),
        case!(a_failed_guard_leaves_nothing),
        case!(a_request_takes_effect_once),
        case!(a_lost_reply_is_found_in_the_receipt),
        case!(sealed_rows_open_only_in_their_place),
        case!(values_come_back_as_written),
        case!(a_row_over_the_limit_is_refused),
        case!(pages_follow_the_key),
        case!(a_table_that_only_shares_a_name_is_refused),
        case!(jobs_of_other_tasks_do_not_fill_a_claim),
        case!(both_databases_refuse_the_same_values),
    ]
}

async fn put(access: &Access<'_>, key: Key, row: Row) -> Result<(), Error> {
    let plan = Plan::new().insert(key, row);
    access.commit(plan, Intent::Step).await.map(drop)
}
async fn text(access: &Access<'_>, id: &str) -> Result<Option<(i64, String)>, Fail> {
    let row = access.one(Keyed::one(note(access, id))).await?;
    let row = row.map(|r| Ok::<_, StoreError>((r.version()?, r.text("text")?.into())));
    Ok(row.transpose()?)
}
fn words(text: &str) -> Row {
    Row::new().set("text", text)
}

async fn everything_outside_the_access_is_refused(w: &World<'_>) -> Check {
    let (mine, other) = (w.space("mine"), w.space("other"));
    let job = w.rights(&mine).await?;
    let notes = job.open(w.store, NOTES);
    let sources = job.open(w.store, SOURCES);
    let theirs = w.rights(&other).await?;
    put(
        &theirs.open(w.store, NOTES),
        Key::new(&NOTE, &other, ["a"]),
        words("x"),
    )
    .await?;

    let query = |space: &Space| Query {
        collection: &SOURCE,
        space: space.clone(),
        source: "s".into(),
        reader: Some("ann".into()),
        what: What::Page {
            generation: 0,
            after: String::new(),
            limit: 1,
        },
    };
    for (why, access, key) in [
        ("space", &notes, Key::new(&NOTE, &other, ["a"])),
        ("feature", &sources, Key::new(&NOTE, &mine, ["a"])),
        ("table", &notes, Key::new(&DIARY, &mine, ["a"])),
    ] {
        let no = Error::Forbidden(why);
        let commit = async |plan| access.commit(plan, Intent::Step).await;
        refused(
            "a read",
            access.read(vec![Keyed::one(key.clone())]).await,
            &no,
        )?;
        let plan = Plan::new();
        refused(
            "a guard",
            commit(plan.clone().guard(Guard::Absent(key.clone()))).await,
            &no,
        )?;
        refused(
            "an insert",
            commit(plan.clone().insert(key.clone(), Row::new())).await,
            &no,
        )?;
        refused(
            "an update",
            commit(plan.clone().update(key.clone(), 1, Row::new())).await,
            &no,
        )?;
        refused("a delete", commit(plan.delete(key, 1)).await, &no)?;
    }
    for (why, access, space) in [("space", &sources, &other), ("feature", &notes, &mine)] {
        let no = Error::Forbidden(why);
        refused("a staged read", access.staged(query(space)).await, &no)?;
    }
    let claimed = Publisher::claim(&notes, &SOURCE, "s", 60, vec![], w.entropy).await;
    refused(
        "a publisher",
        claimed.map(drop),
        &Error::Forbidden("feature"),
    )?;
    let guards = vec![Guard::Absent(Key::new(&NOTE, &other, ["a"]))];
    let claimed = Publisher::claim(&sources, &SOURCE, "s", 60, guards, w.entropy).await;
    refused(
        "a publisher with a guard elsewhere",
        claimed.map(drop),
        &Error::Forbidden("space"),
    )?;
    // The feature may read this table and not change it.
    let grant = Key::new(&GRANT, &mine, ["g"]);
    notes.read(vec![Keyed::one(grant.clone())]).await?;
    refused(
        "a write with a read right",
        put(&notes, grant, Row::new()).await,
        &Error::Forbidden("feature"),
    )?;
    // One step outside spoils a plan that is otherwise fine.
    let mixed = Plan::new()
        .insert(note(&notes, "b"), Row::new())
        .delete(Key::new(&NOTE, &other, ["a"]), 1);
    refused(
        "a mixed plan",
        notes.commit(mixed, Intent::Step).await,
        &Error::Forbidden("space"),
    )?;
    same(
        "the mixed plan",
        &notes.one(Keyed::one(note(&notes, "b"))).await?,
        &None,
    )?;
    Ok("3 ways out, each for reads, guards, writes and publishers".into())
}

async fn a_document_needs_its_access_list(w: &World<'_>) -> Check {
    let space = w.space("lists");
    let job = w.rights(&space).await?;
    let access = job.open(w.store, NOTES);
    let document = |id: &str| Key::new(&DOCUMENT, &space, [id]);
    let plan = Plan::new()
        .insert(Key::new(&LIST, &space, ["team", "ann"]), Row::new())
        .insert(document("listed"), words("x").set("readers", "team"))
        .insert(document("unlisted"), words("x"));
    access.commit(plan, Intent::Step).await?;

    let no = Error::Forbidden("reader");
    let all = Keyed::first(Key::new(&DOCUMENT, &space, [] as [&str; 0]), 10);
    refused(
        "a read without a person",
        access.read(vec![all.clone()]).await,
        &no,
    )?;
    for (person, want) in [("ann", vec!["listed"]), ("bob", vec![])] {
        let rows = access.read(vec![all.clone().readable_by(person)]).await?;
        let ids: Result<Vec<_>, _> = rows[0].iter().map(|r| r.text("id")).collect();
        same(&format!("documents of {person}"), &ids?, &want)?;
    }
    let edit = |id| Plan::new().update(document(id), 1, words("y"));
    refused(
        "an edit without the list",
        access.commit(edit("listed"), Intent::Step).await,
        &no,
    )?;
    for (id, person) in [("listed", "bob"), ("unlisted", "ann")] {
        let plan = edit(id).guard(Guard::Reader(document(id), person.into()));
        refused(
            "an edit by a stranger",
            access.commit(plan, Intent::Step).await,
            &conflict("reader"),
        )?;
    }
    let plan = edit("listed").guard(Guard::Reader(document("listed"), "ann".into()));
    access.commit(plan, Intent::Step).await?;
    Ok("one of two people reads and edits one of two documents".into())
}

async fn fifty_parallel_saves_have_one_winner(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("fifty")).await?;
    let access = job.open(w.store, NOTES);
    put(&access, note(&access, "a"), words("start")).await?;
    let save = |i: usize| {
        let plan = Plan::new().update(note(&access, "a"), 1, words(&format!("save {i}")));
        access.commit(plan, Intent::Step)
    };
    let saves = join_all((0..50).map(save)).await;
    let won: Vec<_> = (0..50).filter(|i| saves[*i].is_ok()).collect();
    same("winners", &won.len(), &1)?;
    for lost in saves.into_iter().filter(Result::is_err) {
        refused("a late save", lost, &conflict("version"))?;
    }
    let stored = text(&access, "a").await?;
    same("the note", &stored, &Some((2, format!("save {}", won[0]))))?;
    Ok("1 of 50".into())
}

async fn parallel_first_edits_both_survive(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("first")).await?;
    let access = job.open(w.store, NOTES);
    let edit = async |word: &str| {
        for _ in 0..20 {
            let key = note(&access, "a");
            let plan = match text(&access, "a").await? {
                None => Plan::new().insert(key, words(word)),
                Some((version, old)) => {
                    Plan::new().update(key, version, words(&format!("{old} {word}")))
                }
            };
            match access.commit(plan, Intent::Step).await {
                Err(Error::Store(StoreError::Conflict(_))) => {}
                other => {
                    other?;
                    return Ok(());
                }
            }
        }
        Err(Fail::Broken("no progress".into()))
    };
    for result in join_all(["one", "two", "three"].map(edit)).await {
        result?;
    }
    let (version, all) = text(&access, "a").await?.unwrap_or_default();
    let mut all: Vec<_> = all.split(' ').collect();
    all.sort_unstable();
    same("edits", &(version, all), &(3, vec!["one", "three", "two"]))?;
    Ok("three people start the same note".into())
}

async fn a_right_that_ends_before_the_commit_stops_it(w: &World<'_>) -> Check {
    let space = w.space("revoked");
    let job = w.rights(&space).await?;
    let access = job.open(w.store, NOTES);
    put(&access, note(&access, "a"), words("before")).await?;
    let (version, _) = text(&access, "a").await?.unwrap_or_default();
    jobs::cancel(w.store, &space, "rights").await?;
    let no = Error::Forbidden("access");
    let plan = Plan::new().update(note(&access, "a"), version, words("after"));
    refused(
        "a commit after the revocation",
        access.commit(plan, Intent::Step).await,
        &no,
    )?;
    // A new right for the same place does not revive the old one.
    let again = w.rights(&space).await?.open(w.store, NOTES);
    same(
        "the note",
        &text(&again, "a").await?,
        &Some((1, "before".into())),
    )?;
    Ok("cancelled between read and commit".into())
}

async fn a_reader_removed_before_the_commit_stops_it(w: &World<'_>) -> Check {
    let space = w.space("unlisted");
    let job = w.rights(&space).await?;
    let access = job.open(w.store, NOTES);
    let (list, document) = (
        Key::new(&LIST, &space, ["team", "ann"]),
        Key::new(&DOCUMENT, &space, ["d"]),
    );
    let plan = Plan::new()
        .insert(list.clone(), Row::new())
        .insert(document.clone(), words("x").set("readers", "team"));
    access.commit(plan, Intent::Step).await?;
    let rows = access
        .read(vec![Keyed::one(document.clone()).readable_by("ann")])
        .await?;
    same("ann reads", &rows[0].len(), &1)?;
    access
        .commit(Plan::new().delete(list, 1), Intent::Step)
        .await?;
    let plan = Plan::new()
        .guard(Guard::Reader(document, "ann".into()))
        .insert(note(&access, "quote"), words("x"));
    refused(
        "a quote",
        access.commit(plan, Intent::Step).await,
        &conflict("reader"),
    )?;
    Ok("removed from the list between read and commit".into())
}

async fn an_absent_row_stays_absent(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("absent")).await?;
    let access = job.open(w.store, NOTES);
    let plan = |id| {
        Plan::new()
            .guard(Guard::Absent(note(&access, "a")))
            .insert(note(&access, id), Row::new())
    };
    access.commit(plan("b"), Intent::Step).await?;
    put(&access, note(&access, "a"), Row::new()).await?;
    refused(
        "a plan that needs no `a`",
        access.commit(plan("c"), Intent::Step).await,
        &conflict("absent"),
    )?;
    Ok(String::new())
}

async fn a_time_limit_is_checked_by_the_database(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("before")).await?;
    let access = job.open(w.store, NOTES);
    for (id, seconds) in [("open", 30), ("over", 0)] {
        put(
            &access,
            note(&access, id),
            Row::new().set("until", Value::InSeconds(seconds)),
        )
        .await?;
    }
    let plan = |id: &str| {
        Plan::new()
            .guard(Guard::Before(note(&access, id), "until"))
            .insert(note(&access, &format!("{id} used")), Row::new())
    };
    access.commit(plan("open"), Intent::Step).await?;
    refused(
        "a plan after its time",
        access.commit(plan("over"), Intent::Step).await,
        &conflict("before"),
    )?;
    Ok("30 s left passes, 0 s does not".into())
}

/// The runner repeats all cases with a host clock that is 45 s ahead and 45 s behind.
async fn only_database_time_ends_a_lease(w: &World<'_>) -> Check {
    let space = w.space("clock");
    let claim = async |holder: &str, seconds| -> Result<usize, Fail> {
        let jobs = jobs::claim(w.store, &[&TASK], holder, seconds, 1000).await?;
        Ok(jobs.iter().filter(|j| j.space == space).count())
    };
    jobs::ensure(w.store, &space, "later", &TASK, 30).await?;
    same("claims 30 s too early", &claim("a", 30).await?, &0)?;
    jobs::ensure(w.store, &space, "now", &TASK, 0).await?;
    same("claims of a due job", &claim("a", 30).await?, &1)?;
    same("claims with 30 s left", &claim("b", 30).await?, &0)?;
    jobs::cancel(w.store, &space, "now").await?;
    jobs::ensure(w.store, &space, "short", &TASK, 0).await?;
    same("claims for 0 s", &claim("a", 0).await?, &1)?;
    (w.pause)(5).await;
    same("claims of an expired lease", &claim("b", 30).await?, &1)?;

    // A plan that names the lease itself, as a claim does.
    let job = w.rights(&space).await?;
    let access = job.open(w.store, NOTES);
    put(
        &access,
        note(&access, "a"),
        Row::new().set("until", Value::InSeconds(30)),
    )
    .await?;
    let plan = Plan::new()
        .guard(Guard::Expired(note(&access, "a"), "until"))
        .insert(note(&access, "b"), Row::new());
    refused(
        "a takeover with 30 s left",
        access.commit(plan, Intent::Step).await,
        &conflict("expired"),
    )?;
    Ok("30 s left is not over, whatever the host thinks".into())
}

async fn one_worker_claims_a_job(w: &World<'_>) -> Check {
    let space = w.space("workers");
    jobs::ensure(w.store, &space, "job", &TASK, 0).await?;
    jobs::ensure(w.store, &space, "job", &TASK, 0).await?;
    let claim = async |i| jobs::claim(w.store, &[&TASK], &format!("worker {i}"), 60, 1000).await;
    let all = join_all((0..10).map(claim)).await;
    let mut mine = Vec::new();
    for claimed in all {
        mine.extend(claimed?.into_iter().filter(|j| j.space == space));
    }
    same("claims", &mine.len(), &1)?;
    // The result and the release are one commit, and a second finish finds no lease.
    let (access, late) = (mine[0].open(w.store, NOTES), mine[0].open(w.store, NOTES));
    let plan = Plan::new().insert(note(&access, "done"), Row::new());
    access.finish(plan, Some(0)).await?;
    let plan = Plan::new().insert(note(&late, "twice"), Row::new());
    refused(
        "a second finish",
        late.finish(plan, None).await,
        &Error::Forbidden("access"),
    )?;
    let again = jobs::claim(w.store, &[&TASK], "next", 60, 1000).await?;
    let again: Vec<_> = again.into_iter().filter(|j| j.space == space).collect();
    same("claims after the release", &again.len(), &1)?;
    again[0]
        .open(w.store, NOTES)
        .finish(Plan::new(), None)
        .await?;
    let none = jobs::claim(w.store, &[&TASK], "last", 60, 1000).await?;
    same(
        "claims after the end",
        &none.iter().any(|j| j.space == space),
        &false,
    )?;
    Ok("1 of 10".into())
}

async fn a_failed_guard_leaves_nothing(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("nothing")).await?;
    let access = job.open(w.store, NOTES);
    put(&access, note(&access, "z"), words("old")).await?;
    let plan = Plan::new()
        .insert(note(&access, "a"), Row::new())
        .insert(note(&access, "b"), Row::new())
        .update(note(&access, "z"), 7, words("new"));
    refused(
        "a stale plan",
        access.commit(plan, Intent::Step).await,
        &conflict("version"),
    )?;
    let all = Keyed::first(Key::new(&NOTE, access.space(), [] as [&str; 0]), 10);
    same("notes", &access.read(vec![all]).await?[0].len(), &1)?;
    same(
        "the note",
        &text(&access, "z").await?,
        &Some((1, "old".into())),
    )?;
    let twice = Plan::new()
        .update(note(&access, "z"), 1, words("one"))
        .delete(note(&access, "z"), 1);
    let twice = access.commit(twice, Intent::Step).await;
    let invalid = Error::Store(StoreError::Invalid("a plan writes a key once"));
    refused("two writes of one key", twice, &invalid)?;
    Ok(String::new())
}

fn request(id: &str, digest: &str) -> Intent {
    Intent::Request {
        id: id.into(),
        digest: digest.into(),
        action: "edit",
    }
}
async fn a_request_takes_effect_once(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("once")).await?;
    let access = job.open(w.store, NOTES);
    put(&access, note(&access, "a"), words("start")).await?;
    let plan = || Plan::new().update(note(&access, "a"), 1, words("new"));
    let all = join_all((0..10).map(|_| access.commit(plan(), request("r", "x")))).await;
    let mut fresh = 0;
    for receipt in all {
        fresh += usize::from(!receipt?.replayed);
    }
    same("first deliveries", &fresh, &1)?;
    same(
        "the note",
        &text(&access, "a").await?,
        &Some((2, "new".into())),
    )?;
    let other = access.commit(plan(), request("r", "y")).await;
    refused("the id with other content", other, &Error::RequestReused)?;
    Ok("10 copies, one change, ten equal answers".into())
}

async fn a_lost_reply_is_found_in_the_receipt(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("lost")).await?;
    let lossy = Faulty::new(w.store);
    lossy.plan([Fault::Lose]);
    let access = job.open(&lossy, NOTES);
    let plan = Plan::new().insert(note(&access, "a"), words("x"));
    let receipt = access.commit(plan, request("r", "x")).await?;
    same("replayed", &receipt.replayed, &true)?;
    same(
        "the note",
        &text(&access, "a").await?,
        &Some((1, "x".into())),
    )?;
    Ok(String::new())
}

async fn sealed_rows_open_only_in_their_place(w: &World<'_>) -> Check {
    let (ann, bob) = (w.space("ann"), w.space("bob"));
    let ring = Keyring::new("contract", [(1, [7; 32])])?;
    let (vault, wrapped) = ring.create(ann.as_str(), w.entropy)?;
    let sealed = vault.seal("note", &["a"], 1, "비밀 메모".as_bytes(), w.entropy)?;
    let job = w.rights(&ann).await?;
    let access = job.open(w.store, NOTES);
    put(
        &access,
        note(&access, "a"),
        Row::new().set("sealed", sealed),
    )
    .await?;

    let row = access.one(Keyed::one(note(&access, "a"))).await?;
    let stored = row
        .ok_or(Fail::Broken("no note".into()))?
        .blob("sealed")?
        .to_vec();
    let plain = "비밀".as_bytes();
    same(
        "readable bytes",
        &stored.windows(plain.len()).any(|w| w == plain),
        &false,
    )?;
    let vault = ring.open(ann.as_str(), &wrapped)?;
    let opened = vault.open("note", &["a"], 1, &stored)?;
    same("the text", &opened.as_slice(), &"비밀 메모".as_bytes())?;

    // Somebody with write access to the database copies the row to another person.
    let job = w.rights(&bob).await?;
    let access = job.open(w.store, NOTES);
    put(
        &access,
        note(&access, "a"),
        Row::new().set("sealed", stored),
    )
    .await?;
    let row = access.one(Keyed::one(note(&access, "a"))).await?;
    let copied = row
        .ok_or(Fail::Broken("no copy".into()))?
        .blob("sealed")?
        .to_vec();
    let (theirs, _) = ring.create(bob.as_str(), w.entropy)?;
    same(
        "the copy opens",
        &theirs.open("note", &["a"], 1, &copied).is_ok(),
        &false,
    )?;
    same(
        "the wrapped key opens",
        &ring.open(bob.as_str(), &wrapped).is_ok(),
        &false,
    )?;
    Ok(String::new())
}

async fn values_come_back_as_written(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("values")).await?;
    let access = job.open(w.store, NOTES);
    let bytes: Vec<u8> = (0..=255).cycle().take(300_000).collect();
    let rows = [
        (
            "plain",
            words("한국어 🗓️ \"quoted\" \\ \n").set("number", 9_007_199_254_740_991),
        ),
        (
            "empty",
            words("")
                .set("number", -9_007_199_254_740_991)
                .set("sealed", Vec::new()),
        ),
        ("bytes", Row::new().set("sealed", bytes)),
        ("json", words("[1, null]").set("until", 0)),
    ];
    let plan = rows.iter().fold(Plan::new(), |plan, (id, row)| {
        plan.insert(note(&access, id), row.clone())
    });
    access.commit(plan, Intent::Step).await?;
    for (id, row) in rows {
        let got = access.one(Keyed::one(note(&access, id))).await?;
        let got = got.ok_or(Fail::Broken(format!("no row {id}")))?;
        for column in ["text", "number", "sealed", "until"] {
            let want = row.get(column).unwrap_or(&Value::Null);
            same(&format!("{column} of {id}"), &got.get(column), &Some(want))?;
        }
    }
    for (what, row) in [
        (
            "a number beyond 2^53",
            Row::new().set("number", 1_i64 << 53),
        ),
        ("text with NUL", words("a\0b")),
        ("text in a number", Row::new().set("number", "1")),
    ] {
        let invalid = Error::Store(StoreError::Invalid("a value does not fit its column"));
        refused(
            what,
            put(&access, note(&access, "bad"), row).await,
            &invalid,
        )?;
    }
    Ok(String::new())
}

async fn a_row_over_the_limit_is_refused(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("large")).await?;
    let access = job.open(w.store, NOTES);
    // Base64 adds a third. Key and punctuation take the rest of the 2,000,000 bytes.
    let sealed = |bytes: usize| Row::new().set("sealed", vec![7_u8; bytes]);
    let fits = limits::ROW_BYTES / 4 * 3 - 300;
    put(&access, note(&access, "fits"), sealed(fits)).await?;
    let row = access.one(Keyed::one(note(&access, "fits"))).await?;
    let size = row.map(|r| r.blob("sealed").map(<[u8]>::len)).transpose()?;
    same("bytes", &size, &Some(fits))?;
    let over = put(&access, note(&access, "over"), sealed(fits + 300)).await;
    refused(
        "a row over 2 MB",
        over,
        &Error::Store(StoreError::TooLarge("row")),
    )?;
    let plan = (0..5).fold(Plan::new(), |plan, i| {
        plan.insert(note(&access, &format!("{i}")), sealed(fits))
    });
    let over = access.commit(plan, Intent::Step).await;
    refused(
        "a batch over its limit",
        over,
        &Error::Store(StoreError::TooLarge("batch")),
    )?;
    Ok(format!("{fits} bytes in one row"))
}

async fn pages_follow_the_key(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("pages")).await?;
    let access = job.open(w.store, NOTES);
    let plan = [10, 9, 100, 2]
        .into_iter()
        .fold(Plan::new(), |plan, n: i64| {
            let key = [Value::from("a"), n.into()];
            plan.insert(Key::new(&LINE, access.space(), key), Row::new())
        });
    access.commit(plan, Intent::Step).await?;
    let list = || Key::new(&LINE, access.space(), ["a"]);
    let selects = vec![
        Keyed::first(list(), 3),
        Keyed::after(list(), 9, 10),
        Keyed::last(list()).only(&["number"]),
    ];
    let mut got = Vec::new();
    for rows in access.read(selects).await? {
        let numbers: Result<Vec<_>, _> = rows.iter().map(|r| r.int("number")).collect();
        got.push(numbers?);
    }
    let want = vec![vec![2, 9, 10], vec![10, 100], vec![100]];
    same("pages", &got, &want)?;
    // A list names whole keys. Here `a` alone has four rows, which no limit could know.
    let part = Key::new(&LINE, access.space(), [] as [&str; 0]);
    let part = access
        .read(vec![Keyed::among(part, vec!["a".into(), "b".into()])])
        .await;
    let invalid = Error::Store(StoreError::Invalid("the key has no such next part"));
    refused("a list of half keys", part, &invalid)?;
    for people in [["ann", "bob"], ["bob", "ann"]] {
        let keys = people.map(String::from).to_vec();
        let plan = people.iter().fold(Plan::new(), |plan, person| {
            let key = Key::new(&LIST, access.space(), [people[0], person]);
            plan.insert(key, Row::new())
        });
        access.commit(plan, Intent::Step).await?;
        let list = Key::new(&LIST, access.space(), [people[0]]);
        let rows = access.read(vec![Keyed::among(list, keys)]).await?;
        same("people of a list", &rows[0].len(), &2)?;
    }
    let over = Keyed::first(list(), limits::PAGE + 1);
    let over = access.read(vec![over]).await;
    refused(
        "a page over the limit",
        over,
        &Error::Store(StoreError::TooLarge("page")),
    )?;
    Ok(String::new())
}

async fn a_table_that_only_shares_a_name_is_refused(w: &World<'_>) -> Check {
    let space = w.space("lookalike");
    let job = w.rights(&space).await?;
    let no = Error::Forbidden("table");
    for feature in [NOTES, SOURCES] {
        let access = job.open(w.store, feature);
        let key = Key::new(&FAKE_DOCUMENT, &space, ["d"]);
        refused(
            "a read",
            access.read(vec![Keyed::one(key.clone())]).await,
            &no,
        )?;
        for plan in [
            Plan::new().guard(Guard::Absent(key.clone())),
            Plan::new().insert(key.clone(), words("x")),
            Plan::new().delete(key, 1),
        ] {
            refused("a plan", access.commit(plan, Intent::Step).await, &no)?;
        }
    }
    let access = job.open(w.store, SOURCES);
    let claimed = Publisher::claim(&access, &FAKE_SOURCE, "s", 60, vec![], w.entropy).await;
    refused("a claim", claimed.map(drop), &no)?;
    let query = Query {
        collection: &FAKE_SOURCE,
        space: space.clone(),
        source: "s".into(),
        reader: None,
        what: What::Page {
            generation: 0,
            after: String::new(),
            limit: 1,
        },
    };
    refused("a page", access.staged(query).await, &no)?;
    Ok(String::new())
}

/// Nobody runs the other task any more, so its jobs stay due.
async fn jobs_of_other_tasks_do_not_fill_a_claim(w: &World<'_>) -> Check {
    let space = w.space("tasks");
    let old = ["old 1", "old 2", "old 3"];
    for id in old {
        jobs::ensure(w.store, &space, id, &RETIRED, 0).await?;
    }
    (w.pause)(5).await;
    jobs::ensure(w.store, &space, "mine", &MAIL, 0).await?;
    let ids = |jobs: Vec<jobs::Job>| -> Vec<String> {
        let mine = jobs.into_iter().filter(|j| j.space == space);
        mine.map(|j| j.id).collect()
    };
    let claimed = jobs::claim(w.store, &[&MAIL], "worker", 60, 1).await?;
    let none = jobs::claim(w.store, &[], "worker", 60, 1).await?;
    let both = jobs::claim(w.store, &[&MAIL, &RETIRED], "worker", 60, 1000).await?;
    for id in old.into_iter().chain(["mine"]) {
        jobs::cancel(w.store, &space, id).await?;
    }
    same("a claim of one job", &ids(claimed), &vec!["mine".into()])?;
    same("a claim for no task", &ids(none), &vec![])?;
    same(
        "a claim for both tasks",
        &ids(both),
        &old.map(String::from).into(),
    )?;
    Ok("3 older jobs of a retired task".into())
}

/// Each of these would reach one database and fail, change or vanish in the other.
async fn both_databases_refuse_the_same_values(w: &World<'_>) -> Check {
    let space = w.space("unfit");
    let job = w.rights(&space).await?;
    let (notes, sources) = (job.open(w.store, NOTES), job.open(w.store, SOURCES));
    let mut random = [0; 2250];
    w.entropy.fill(&mut random)?;
    let long = BASE64.encode(random);
    let broken = Space::new("a\0b");
    let mut results: Vec<(&str, Result<(), Error>)> = Vec::new();

    for (what, id) in [("a long key", long.as_str()), ("NUL in a key", "a\0b")] {
        let plan = Plan::new().insert(note(&notes, id), Row::new());
        let commit = notes.commit(plan, Intent::Step).await;
        results.push((what, commit.map(drop)));
    }
    for (what, select) in [
        (
            "NUL in a list of keys",
            Keyed::among(
                Key::new(&NOTE, &space, [] as [&str; 0]),
                vec!["a\0b".into()],
            ),
        ),
        (
            "NUL in a person",
            Keyed::first(Key::new(&DOCUMENT, &space, [] as [&str; 0]), 1).readable_by("a\0b"),
        ),
    ] {
        results.push((what, notes.read(vec![select]).await.map(drop)));
    }
    let guard = Guard::Lease {
        key: SOURCE.head_key(&space, "s"),
        holder: "a\0b".into(),
        fence: 1,
    };
    let plan = Plan::new().guard(guard);
    let commit = sources.commit(plan, Intent::Step).await;
    results.push(("NUL in a holder", commit.map(drop)));
    let made = jobs::ensure(w.store, &broken, "a", &TASK, 0).await;
    results.push(("NUL in the space of a write", made));
    let read = jobs::cancel(w.store, &broken, "a").await;
    results.push(("NUL in the space of a read", read));

    let item = |key: &str, digest: &str, size| Change::Put {
        key: key.into(),
        digest: digest.into(),
        readers: None,
        size,
        body: Body::Whole(vec![1]),
    };
    let remove = |key: &str| Change::Remove(key.into());
    let mut publisher = Publisher::claim(&sources, &SOURCE, "s", 600, vec![], w.entropy).await?;
    publisher.begin().await?;
    for (what, change) in [
        ("an item without a key", item("", "1", 1)),
        ("an item size of 2^53", item("a", "1", 1 << 53)),
        ("an item with a long key", item(&long, "1", 1)),
        ("NUL in an item key", item("a\0b", "1", 1)),
        ("NUL in an item digest", item("a", "a\0b", 1)),
        ("a removal without a key", remove("")),
        ("a removal of a long key", remove(&long)),
    ] {
        let mut result = publisher.push(change).await;
        if result.is_ok() {
            result = publisher.flush().await;
        }
        results.push((what, result));
    }
    // The publisher took none of them.
    publisher.push(item("fits", "1", 1)).await?;
    let published = publisher.publish(None).await;
    for (what, page) in [
        (
            "a page of generation 2^53",
            What::Page {
                generation: 1 << 53,
                after: String::new(),
                limit: 1,
            },
        ),
        (
            "a page after NUL",
            What::Page {
                generation: 0,
                after: "a\0b".into(),
                limit: 1,
            },
        ),
    ] {
        let query = Query {
            collection: &SOURCE,
            space: space.clone(),
            source: "s".into(),
            reader: Some("ann".into()),
            what: page,
        };
        results.push((what, sources.staged(query).await.map(drop)));
    }

    let unfit = Err(Error::Store(StoreError::Invalid(
        "a value does not fit its column",
    )));
    let count = results.len();
    let wrong: Vec<_> = results.into_iter().filter(|(_, r)| *r != unfit).collect();
    if !wrong.is_empty() {
        return Err(Fail::Violation(format!("not refused for good: {wrong:?}")));
    }
    same("the publication", &published, &Ok(1))?;
    same("an empty read", &notes.read(vec![]).await, &Ok(vec![]))?;
    Ok(format!("{count} values"))
}
