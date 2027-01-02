use crate::fixture::{CLOCK, GRANT, LIST, SOURCE, SOURCES, rights};
use crate::world::{Case, Check, Fail, Fault, Faulty, World, case, conflict, refused, same};
use futures_util::future::join_all;
use platform_identity::{
    Access, Body, Change, Error, Intent, Io, Position, Publisher, Rows, Sealed, Store,
};
use platform_store::{
    Guard, Key, Keyed, Plan, Row, Select, Space, StoreError, Value,
    staged::{Query, What},
};
use platform_vault::Entropy;
use std::collections::BTreeMap;

pub fn cases() -> Vec<Case> {
    vec![
        case!(a_publisher_dies_between_any_two_steps),
        case!(an_old_publisher_cannot_continue),
        case!(a_publisher_without_time_left_cannot_publish, without "lease"),
        case!(a_grant_that_ends_while_staging_stops_the_publication, without "version"),
        case!(a_late_undo_spares_the_new_stage, without "abandoned"),
        case!(a_stage_closes_only_when_it_is_clean, without "clean"),
        case!(every_reply_of_a_publication_is_lost),
        case!(a_publication_continues_in_another_process),
        case!(readers_sync_between_any_two_generations),
        case!(a_change_of_readers_is_a_change_of_the_item),
        case!(old_generations_go_without_a_short_page),
        case!(a_large_item_comes_back_whole),
        case!(a_published_generation_cannot_change, without "value"),
        case!(a_raised_floor_leaves_the_publisher_usable),
        case!(a_floor_does_not_follow_the_next_claim),
        case!(a_feed_from_an_unknown_generation_starts_again),
    ]
}

/// What a reader sees: key to digest.
pub type View = BTreeMap<String, String>;
pub const ANN: &str = "ann";

pub fn put(key: &str, digest: &str) -> Change {
    Change::Put {
        key: key.into(),
        digest: digest.into(),
        readers: Some("all".into()),
        size: 1,
        body: Body::Whole(digest.as_bytes().to_vec()),
    }
}
fn chunked(key: &str, digest: &str, chunks: usize) -> Change {
    Change::Put {
        key: key.into(),
        digest: digest.into(),
        readers: Some("all".into()),
        size: 1,
        body: Body::Chunks((0..chunks).map(|i| vec![i as u8; 1000]).collect()),
    }
}
fn apply(view: &mut View, changes: &[Change]) {
    for change in changes {
        match change {
            Change::Put { key, digest, .. } => drop(view.insert(key.clone(), digest.clone())),
            Change::Remove(key) => drop(view.remove(key)),
        }
    }
}
/// The access list `all` with ann in it.
pub async fn readers(access: &Access<'_>) -> Result<(), Fail> {
    let plan = Plan::new().insert(Key::new(&LIST, access.space(), ["all", ANN]), Row::new());
    access.commit(plan, Intent::Step).await?;
    Ok(())
}
pub async fn claim<'a>(
    entropy: &dyn Entropy,
    access: &'a Access<'a>,
) -> Result<Publisher<'a>, Error> {
    Publisher::claim(access, &SOURCE, "s", 600, vec![], entropy).await
}
async fn publish(
    entropy: &dyn Entropy,
    access: &Access<'_>,
    changes: &[Change],
) -> Result<i64, Fail> {
    let mut publisher = claim(entropy, access).await?;
    while publisher.undo().await? {}
    publisher.begin().await?;
    for change in changes {
        publisher.push(change.clone()).await?;
    }
    Ok(publisher.publish(None).await?)
}
/// Ends the lease of the current holder, as time would.
pub async fn expire(w: &World<'_>, space: &Space, source: &str) -> Result<(), Fail> {
    let job = rights(w.store, space, "clock", &CLOCK).await?;
    let access = job.open(w.store, SOURCES);
    let key = SOURCE.head_key(space, source);
    let head = access.one(Keyed::one(key.clone())).await?;
    let version = head.ok_or(Fail::Broken("no head".into()))?.version()?;
    let row = Row::new().set("lease_until", Value::InSeconds(0));
    let plan = Plan::new().update(key, version, row);
    Ok(access.finish(plan, None).await?)
}
pub async fn head(access: &Access<'_>) -> Result<i64, Fail> {
    let key = SOURCE.head_key(access.space(), "s");
    let head = access.one(Keyed::one(key)).await?;
    Ok(head.map_or(Ok(0), |h| h.int("generation"))?)
}
pub async fn query(access: &Access<'_>, reader: &str, what: What) -> Result<Vec<Row>, Error> {
    let query = Query {
        collection: &SOURCE,
        space: access.space().clone(),
        source: "s".into(),
        reader: Some(reader.into()),
        what,
    };
    access.staged(query).await
}
pub async fn view(
    access: &Access<'_>,
    reader: &str,
    generation: i64,
    limit: u32,
) -> Result<View, Fail> {
    let (mut view, mut after) = (View::new(), String::new());
    loop {
        let page = What::Page {
            generation,
            after: after.clone(),
            limit,
        };
        let rows = query(access, reader, page).await?;
        for row in &rows {
            let (key, digest) = (row.text("item_key")?, row.text("digest")?);
            if view.insert(key.into(), digest.into()).is_some() {
                return Err(Fail::Violation(format!("two rows for {key}")));
            }
        }
        match rows.last() {
            Some(row) if rows.len() == limit as usize => after = row.text("item_key")?.into(),
            _ => return Ok(view),
        }
    }
}
/// Applies the changes between two generations to a copy.
async fn sync(
    access: &Access<'_>,
    reader: &str,
    from: i64,
    to: i64,
    copy: &mut View,
) -> Result<(), Fail> {
    for removals in [true, false] {
        let mut after = (0, String::new());
        loop {
            let limit = 3;
            let what = if removals {
                What::Removed {
                    from,
                    to,
                    after: after.clone(),
                    limit,
                }
            } else {
                What::Added {
                    from,
                    to,
                    after: after.clone(),
                    limit,
                }
            };
            let rows = query(access, reader, what).await?;
            for row in &rows {
                let key = row.text("item_key")?;
                if removals {
                    if copy.remove(key).is_none() {
                        return Err(Fail::Violation(format!("{reader} learns about {key}")));
                    }
                } else {
                    copy.insert(key.into(), row.text("digest")?.into());
                }
            }
            let Some(last) = rows.last().filter(|_| rows.len() == limit as usize) else {
                break;
            };
            let column = if removals { "generation" } else { "added_gen" };
            after = (last.int(column)?, last.text("item_key")?.into());
        }
    }
    Ok(())
}

fn first() -> Vec<Change> {
    let mut all: Vec<_> = (0..12).map(|i| put(&format!("k{i:02}"), "1")).collect();
    all.push(chunked("big", "1", 3));
    all
}
/// Replaces, removes and adds, replaces a large item, and names two keys twice: the last one wins.
fn second() -> Vec<Change> {
    vec![
        put("k00", "2"),
        put("k01", "2"),
        Change::Remove("k02".into()),
        put("new", "2"),
        chunked("big", "2", 2),
        put("k00", "3"),
        Change::Remove("k01".into()),
        chunked("other", "2", 1),
    ]
}

/// The publisher stops after every step, and each one that cleans up after it stops too.
async fn a_publisher_dies_between_any_two_steps(w: &World<'_>) -> Check {
    let (changes, mut stops) = (second(), 0);
    for steps in 0..=changes.len() {
        let space = w.space(&format!("dies{steps}"));
        let job = w.rights(&space).await?;
        let access = job.open(w.store, SOURCES);
        readers(&access).await?;
        publish(w.entropy, &access, &first()).await?;
        let (mut old, mut new) = (View::new(), View::new());
        apply(&mut old, &first());
        let unchanged = async |when: &str| -> Result<(), Fail> {
            let seen = view(&access, ANN, head(&access).await?, 5).await?;
            same(
                &format!("the view after {steps} steps, {when}"),
                &seen,
                &old,
            )?;
            let next = What::Page {
                generation: 2,
                after: String::new(),
                limit: 5,
            };
            refused(
                "the next generation",
                query(&access, ANN, next).await,
                &Error::Reset,
            )
        };
        let mut publisher = claim(w.entropy, &access).await?;
        publisher.begin().await?;
        for change in &changes[..steps] {
            publisher.push(change.clone()).await?;
            publisher.flush().await?;
        }
        unchanged("killed").await?;
        loop {
            expire(w, access.space(), "s").await?;
            let mut next = claim(w.entropy, &access).await?;
            refused(
                "a stage over an old one",
                next.begin().await,
                &conflict("absent"),
            )?;
            stops += 1;
            let more = next.undo().await?;
            unchanged("half undone").await?;
            if !more {
                break;
            }
        }
        expire(w, access.space(), "s").await?;
        publish(w.entropy, &access, &changes).await?;
        apply(&mut new, &first());
        apply(&mut new, &changes);
        same(
            "the second generation",
            &view(&access, ANN, 2, 5).await?,
            &new,
        )?;
        sync(&access, ANN, 1, 2, &mut old).await?;
        same("a synced copy", &old, &new)?;
    }
    Ok(format!(
        "{} publishers and {stops} cleaners stopped",
        changes.len() + 1
    ))
}

async fn an_old_publisher_cannot_continue(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("zombie")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    let mut old = claim(w.entropy, &access).await?;
    old.begin().await?;
    old.push(put("old", "1")).await?;
    old.flush().await?;
    refused(
        "a claim of a held source",
        claim(w.entropy, &access).await,
        &conflict("expired"),
    )?;
    expire(w, access.space(), "s").await?;
    // The takeover is at the same step of the same generation as the old publisher.
    let mut new = claim(w.entropy, &access).await?;
    while new.undo().await? {}
    new.begin().await?;
    new.push(put("new", "1")).await?;
    new.flush().await?;
    old.push(put("old", "2")).await?;
    refused("a late step", old.flush().await, &conflict("lease"))?;
    refused("a late undo", old.undo().await, &conflict("lease"))?;
    refused("a late floor", old.raise_floor(0).await, &conflict("lease"))?;
    refused(
        "a late publication",
        old.publish(None).await,
        &conflict("lease"),
    )?;
    new.publish(None).await?;
    same(
        "items",
        &view(&access, ANN, 1, 5).await?,
        &View::from([("new".into(), "1".into())]),
    )?;
    Ok("step, undo, floor and publication refused".into())
}

async fn a_publisher_without_time_left_cannot_publish(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("late")).await?;
    let access = job.open(w.store, SOURCES);
    let mut publisher = Publisher::claim(&access, &SOURCE, "s", 2, vec![], w.entropy).await?;
    publisher.begin().await?;
    publisher.push(put("a", "1")).await?;
    publisher.flush().await?;
    (w.pause)(2100).await;
    refused(
        "a publication after the lease",
        publisher.publish(None).await,
        &conflict("lease"),
    )?;
    same("the head", &head(&access).await?, &0)?;
    Ok(String::new())
}

async fn a_grant_that_ends_while_staging_stops_the_publication(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("grant")).await?;
    let access = job.open(w.store, SOURCES);
    let grant = Key::new(&GRANT, access.space(), ["connector"]);
    access
        .commit(Plan::new().insert(grant.clone(), Row::new()), Intent::Step)
        .await?;
    let guards = vec![Guard::Version(grant.clone(), 1)];
    let mut publisher = Publisher::claim(&access, &SOURCE, "s", 600, guards, w.entropy).await?;
    publisher.begin().await?;
    publisher.push(put("a", "1")).await?;
    publisher.flush().await?;
    access
        .commit(Plan::new().delete(grant, 1), Intent::Step)
        .await?;
    refused(
        "a publication without a grant",
        publisher.publish(None).await,
        &conflict("version"),
    )?;
    same("the head", &head(&access).await?, &0)?;
    Ok(String::new())
}

/// The network delivers two undo steps of a publisher again, after it has staged its own rows.
async fn a_late_undo_spares_the_new_stage(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("undo")).await?;
    let faulty = Faulty::new(w.store);
    let access = job.open(&faulty, SOURCES);
    readers(&access).await?;
    publish(w.entropy, &access, &[put("a", "0")]).await?;
    let mut old = claim(w.entropy, &access).await?;
    old.begin().await?;
    old.push(put("a", "1")).await?;
    old.flush().await?;
    expire(w, access.space(), "s").await?;
    let mut new = claim(w.entropy, &access).await?;
    let lost = Error::Store(StoreError::Unknown);
    for step in ["deleting the added row", "taking back the removal"] {
        faulty.plan([Fault::Hold]);
        refused(step, new.undo().await, &lost)?;
        same(step, &new.undo().await?, &true)?;
    }
    same("the last undo", &new.undo().await?, &false)?;
    new.begin().await?;
    new.push(put("a", "2")).await?;
    new.flush().await?;
    for _ in 0..2 {
        let late = faulty.deliver().await.map_err(Error::from);
        refused("a late undo", late, &conflict("abandoned"))?;
    }
    new.publish(None).await?;
    same(
        "the item",
        &view(&access, ANN, 2, 5).await?,
        &View::from([("a".into(), "2".into())]),
    )?;
    Ok(String::new())
}

/// Reads as a database that lost the staged rows of the last moment.
struct Stale<'a>(&'a dyn Store);
impl Store for Stale<'_> {
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows> {
        if let [Select::Staged(query)] = selects.as_slice()
            && query.what.pinned().is_none()
        {
            return Box::pin(async { Ok(vec![vec![]]) });
        }
        self.0.read(selects)
    }
    fn commit(&self, commit: Sealed) -> Io<'_, ()> {
        self.0.commit(commit)
    }
}
async fn a_stage_closes_only_when_it_is_clean(w: &World<'_>) -> Check {
    for (name, change) in [
        ("added", put("b", "1")),
        ("removed", Change::Remove("a".into())),
    ] {
        let job = w.rights(&w.space(&format!("clean-{name}"))).await?;
        let access = job.open(w.store, SOURCES);
        publish(w.entropy, &access, &[put("a", "0")]).await?;
        let mut old = claim(w.entropy, &access).await?;
        old.begin().await?;
        old.push(change).await?;
        old.flush().await?;
        expire(w, access.space(), "s").await?;
        let stale = Stale(w.store);
        let access = job.open(&stale, SOURCES);
        let closed = claim(w.entropy, &access).await?.undo().await;
        refused(
            &format!("closing over {name} rows"),
            closed,
            &conflict("clean"),
        )?;
    }
    Ok(String::new())
}

/// Every commit arrives and none is confirmed.
async fn every_reply_of_a_publication_is_lost(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("replies")).await?;
    readers(&job.open(w.store, SOURCES)).await?;
    let lossy = Faulty::new(w.store);
    let access = job.open(&lossy, SOURCES);
    let mut publisher = claim(w.entropy, &access).await?;
    lossy.plan([Fault::Lose; 100]);
    publisher.begin().await?;
    for change in first() {
        publisher.push(change).await?;
        publisher.flush().await?;
    }
    same("the generation", &publisher.publish(None).await?, &1)?;
    let mut want = View::new();
    apply(&mut want, &first());
    same("items", &view(&access, ANN, 1, 5).await?, &want)?;
    Ok(format!("{} replies", first().len() + 2))
}

async fn a_publication_continues_in_another_process(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("resume")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    let mut one = claim(w.entropy, &access).await?;
    one.begin().await?;
    one.push(put("a", "1")).await?;
    one.flush().await?;
    let position = one
        .position()
        .cloned()
        .ok_or(Fail::Broken("no position".into()))?;
    drop(one);
    let resume = || {
        let position = position.clone();
        Publisher::resume(&access, &SOURCE, "s", 600, vec![], position)
    };
    let mut two = resume();
    two.push(put("b", "1")).await?;
    two.flush().await?;
    // A second delivery of the message writes the same step, and another content is refused.
    let mut copy = resume();
    copy.push(put("b", "1")).await?;
    copy.flush().await?;
    let mut other = resume();
    other.push(put("c", "1")).await?;
    refused(
        "another step at the same place",
        other.flush().await,
        &conflict("version"),
    )?;
    two.publish(None).await?;
    let want = View::from([("a".into(), "1".into()), ("b".into(), "1".into())]);
    same("items", &view(&access, ANN, 1, 5).await?, &want)?;
    Ok(String::new())
}

async fn readers_sync_between_any_two_generations(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("sync")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    let (mut views, mut pairs) = (vec![View::new()], 0);
    for g in 1..=6_usize {
        // Each generation replaces some keys, removes some and brings others back.
        let changes: Vec<_> = (0..9)
            .filter(|i| (i + g) % 3 != 0)
            .map(|i| {
                let key = format!("k{i}");
                if (i * g) % 4 == 3 {
                    Change::Remove(key)
                } else {
                    put(&key, &format!("{g}"))
                }
            })
            .collect();
        publish(w.entropy, &access, &changes).await?;
        let mut next = views[g - 1].clone();
        apply(&mut next, &changes);
        views.push(next);
    }
    for (to, want) in views.iter().enumerate() {
        for (from, old) in views[..=to].iter().enumerate() {
            let mut copy = old.clone();
            sync(&access, ANN, from as i64, to as i64, &mut copy).await?;
            same(&format!("sync {from} to {to}"), &copy, want)?;
            pairs += 1;
        }
        same(
            &format!("generation {to}"),
            &view(&access, ANN, to as i64, 4).await?,
            want,
        )?;
    }
    Ok(format!("{pairs} pairs"))
}

async fn a_change_of_readers_is_a_change_of_the_item(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("audience")).await?;
    let access = job.open(w.store, SOURCES);
    let plan = [["both", "ann"], ["both", "bob"], ["one", "ann"]]
        .into_iter()
        .fold(Plan::new(), |plan, key| {
            plan.insert(Key::new(&LIST, access.space(), key), Row::new())
        });
    access.commit(plan, Intent::Step).await?;
    let item = |key: &str, readers: Option<&str>| Change::Put {
        key: key.into(),
        digest: "1".into(),
        readers: readers.map(Into::into),
        size: 1,
        body: Body::Whole(vec![1]),
    };
    publish(
        w.entropy,
        &access,
        &[
            item("a", Some("both")),
            item("b", Some("one")),
            item("c", None),
        ],
    )
    .await?;
    publish(
        w.entropy,
        &access,
        &[item("a", Some("one")), Change::Remove("b".into())],
    )
    .await?;
    let keys = |view: View| view.into_keys().collect::<String>();
    let mut seen = Vec::new();
    for person in ["ann", "bob", "eve"] {
        let mut copy = view(&access, person, 1, 5).await?;
        seen.push(keys(copy.clone()));
        // Bob never saw `b`, so `sync` fails if the feed tells him that it is gone.
        sync(&access, person, 1, 2, &mut copy).await?;
        same(
            &format!("the copy of {person}"),
            &copy,
            &view(&access, person, 2, 5).await?,
        )?;
        seen.push(keys(copy));
    }
    same(
        "items of ann, bob and eve",
        &seen,
        &["ab", "a", "a", "", "", ""].map(String::from).into(),
    )?;
    let body = What::Items {
        generation: 2,
        keys: vec!["a".into()],
    };
    same(
        "bodies for bob",
        &query(&access, "bob", body).await?.len(),
        &0,
    )?;
    let page = Query {
        collection: &SOURCE,
        space: access.space().clone(),
        source: "s".into(),
        reader: None,
        what: What::Page {
            generation: 2,
            after: String::new(),
            limit: 5,
        },
    };
    refused(
        "a page without a person",
        access.staged(page).await,
        &Error::Forbidden("reader"),
    )?;
    Ok(String::new())
}

async fn old_generations_go_without_a_short_page(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("sweep")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    publish(w.entropy, &access, &first()).await?;
    publish(w.entropy, &access, &second()).await?;
    publish(w.entropy, &access, &[put("k03", "4")]).await?;
    let (two, three) = (
        view(&access, ANN, 2, 5).await?,
        view(&access, ANN, 3, 5).await?,
    );
    let mut collector = claim(w.entropy, &access).await?;
    // Nothing is below the floor yet.
    same("rows to sweep", &collector.sweep().await?, &false)?;
    let beyond = Error::Store(StoreError::Invalid(
        "the floor lies between the old one and the head",
    ));
    refused(
        "a floor above the head",
        collector.raise_floor(4).await,
        &beyond,
    )?;
    collector.raise_floor(2).await?;
    while collector.sweep().await? {}
    expire(w, access.space(), "s").await?;
    for what in [
        What::Page {
            generation: 1,
            after: String::new(),
            limit: 5,
        },
        What::Added {
            from: 1,
            to: 3,
            after: (0, String::new()),
            limit: 5,
        },
        What::Chunks {
            generation: 1,
            key: "big".into(),
            from: 0,
            limit: 5,
        },
    ] {
        refused(
            "a read below the floor",
            query(&access, ANN, what).await,
            &Error::Reset,
        )?;
    }
    same("generation 2", &view(&access, ANN, 2, 5).await?, &two)?;
    same("generation 3", &view(&access, ANN, 3, 5).await?, &three)?;
    let mut copy = two;
    sync(&access, ANN, 2, 3, &mut copy).await?;
    same("a copy of generation 2", &copy, &three)?;
    Ok(String::new())
}

async fn a_large_item_comes_back_whole(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("item")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    let chunks: Vec<Vec<u8>> = (0..16).map(|i| vec![i; 256 * 1024]).collect();
    let item = Change::Put {
        key: "a".into(),
        digest: "1".into(),
        readers: Some("all".into()),
        size: 4 << 20,
        body: Body::Chunks(chunks.clone()),
    };
    publish(w.entropy, &access, &[put("small", "1"), item]).await?;
    let mut got = Vec::new();
    while got.len() < chunks.len() {
        let from = got.len() as i64;
        let what = What::Chunks {
            generation: 1,
            key: "a".into(),
            from,
            limit: 3,
        };
        let rows = query(&access, ANN, what.clone()).await?;
        same(
            "chunks for bob",
            &query(&access, "bob", what).await?.len(),
            &0,
        )?;
        if rows.is_empty() {
            return Err(Fail::Violation("a chunk is missing".into()));
        }
        for row in rows {
            got.push(row.blob("sealed")?.to_vec());
        }
    }
    same("the chunks are equal", &(got == chunks), &true)?;
    let what = What::Items {
        generation: 1,
        keys: vec!["small".into(), "a".into(), "no".into()],
    };
    let rows = query(&access, ANN, what).await?;
    let sizes: Result<Vec<_>, _> = rows.iter().map(|r| r.int("chunks")).collect();
    same("chunk counts", &sizes?, &vec![16, 0])?;
    Ok("4 MiB in 16 chunks".into())
}

/// Continues at a wrong place and with plain writes, both with a lease that is good.
async fn a_published_generation_cannot_change(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("published")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    publish(w.entropy, &access, &[put("a", "1")]).await?;
    let old = View::from([("a".into(), "1".into())]);

    let mut publisher = claim(w.entropy, &access).await?;
    let head = access
        .one(Keyed::one(SOURCE.head_key(access.space(), "s")))
        .await?
        .ok_or(Fail::Broken("no head".into()))?;
    let (fence, holder) = (head.version()?, head.text("holder")?);
    let at = |generation| {
        let position = Position {
            holder: holder.into(),
            fence,
            generation,
            step: 1,
            digest: fence.to_string(),
        };
        Publisher::resume(&access, &SOURCE, "s", 600, vec![], position)
    };
    let begun = at(1).begin().await;
    refused("a second stage of generation 1", begun, &conflict("value"))?;
    publisher.begin().await?;
    let mut late = at(1);
    late.push(put("a", "changed")).await?;
    refused(
        "a step for generation 1",
        late.flush().await,
        &conflict("value"),
    )?;
    for generation in [1, 7] {
        let published = at(generation).publish(None).await;
        refused("a jump of the head", published, &conflict("value"))?;
    }
    same("generation 1", &view(&access, ANN, 1, 5).await?, &old)?;

    let (head, stage) = (
        SOURCE.head_key(access.space(), "s"),
        SOURCE.stage_key(access.space(), "s"),
    );
    let row = || Row::new().set("generation", 1);
    for plan in [
        Plan::new().update(head.clone(), fence, row()),
        Plan::new().delete(head, fence),
        Plan::new().update(stage.clone(), 1, row()),
        Plan::new().delete(stage, 1),
    ] {
        refused(
            "a plain write to a head or stage",
            access.commit(plan, Intent::Step).await,
            &Error::Forbidden("table"),
        )?;
    }
    publisher.push(put("a", "2")).await?;
    same("the next generation", &publisher.publish(None).await?, &2)?;
    Ok("begin, step, publication and plain writes refused".into())
}

/// The floor rises with and without an open stage, and its reply arrives, is lost or is cut off.
async fn a_raised_floor_leaves_the_publisher_usable(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("floor")).await?;
    let faulty = Faulty::new(w.store);
    let access = job.open(&faulty, SOURCES);
    readers(&access).await?;
    publish(w.entropy, &access, &[put("a", "0")]).await?;
    let mut wrong = Vec::new();
    let mut generation = 1;
    for fault in [Fault::None, Fault::Refuse, Fault::Lose, Fault::Cut] {
        for staged in [false, true] {
            let mut publisher = claim(w.entropy, &access).await?;
            let digest = format!("{fault:?} {staged}");
            let result = async {
                if staged {
                    publisher.begin().await?;
                    publisher.push(put("b", &digest)).await?;
                    publisher.flush().await?;
                }
                faulty.plan([fault]);
                if publisher.raise_floor(generation).await.is_err() {
                    publisher.raise_floor(generation).await?;
                }
                while publisher.sweep().await? {}
                if !staged {
                    publisher.begin().await?;
                }
                publisher.push(put("a", &digest)).await?;
                publisher.publish(None).await
            }
            .await;
            faulty.plan([]);
            match result {
                Ok(next) => {
                    generation = next;
                    let seen = view(&access, ANN, next, 5).await?;
                    same("the change", &seen.get("a"), &Some(&digest))?;
                }
                Err(error) => {
                    wrong.push(format!("{digest}: {error}"));
                    expire(w, access.space(), "s").await?;
                    let mut next = claim(w.entropy, &access).await?;
                    while next.undo().await? {}
                    expire(w, access.space(), "s").await?;
                }
            }
        }
    }
    if !wrong.is_empty() {
        return Err(Fail::Violation(format!("publications failed: {wrong:?}")));
    }
    Ok("8 publications over a raised floor".into())
}

/// The lease runs out, and the next claim moves the head to the very fence that a raised floor would
/// have given the old publisher.
async fn a_floor_does_not_follow_the_next_claim(w: &World<'_>) -> Check {
    let mut runs = Vec::new();
    for (staged, asked) in [(false, false), (false, true), (true, false), (true, true)] {
        let space = w.space(&format!("next-{staged}-{asked}"));
        runs.push((staged, asked, w.rights(&space).await?));
    }
    let runs = runs.into_iter().map(|(staged, asked, job)| async move {
        let what = format!("with a stage: {staged}, asked before: {asked}");
        let faulty = Faulty::new(w.store);
        let access = job.open(&faulty, SOURCES);
        readers(&access).await?;
        let mut old = Publisher::claim(&access, &SOURCE, "s", 2, vec![], w.entropy).await?;
        if staged {
            old.begin().await?;
            old.push(put("old", "1")).await?;
            old.flush().await?;
        }
        if asked {
            faulty.plan([Fault::Hold]);
            let lost = Error::Store(StoreError::Unknown);
            refused("a floor without a reply", old.raise_floor(0).await, &lost)?;
        }
        // Not `expire`, which moves the fence itself.
        (w.pause)(2100).await;
        let mut new = claim(w.entropy, &access).await?;
        while new.undo().await? {}
        new.begin().await?;
        new.push(put("new", "1")).await?;
        new.flush().await?;
        let late = old.raise_floor(0).await;
        refused(&what, late, &conflict("lease"))?;
        if asked {
            let late = faulty.deliver().await.map_err(Error::from);
            refused("a floor delivered late", late, &conflict("lease"))?;
        }
        new.publish(None).await?;
        let want = View::from([("new".into(), "1".into())]);
        same("items", &view(&access, ANN, 1, 5).await?, &want)
    });
    let ends = join_all(runs).await;
    let wrong: Vec<_> = ends.into_iter().filter_map(Result::err).collect();
    if !wrong.is_empty() {
        return Err(Fail::Violation(format!("late floors: {wrong:?}")));
    }
    Ok("4 old publishers refused".into())
}

/// After a database is restored, a client may be ahead of the head. It must not hear "no changes".
async fn a_feed_from_an_unknown_generation_starts_again(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("ahead")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    publish(w.entropy, &access, &[put("a", "1")]).await?;
    publish(w.entropy, &access, &[put("a", "2")]).await?;
    for (from, to) in [(7, 2), (7, 7), (2, 1), (1, 3)] {
        let after = (0, String::new());
        let limit = 5;
        for what in [
            What::Added {
                from,
                to,
                after: after.clone(),
                limit,
            },
            What::Removed {
                from,
                to,
                after,
                limit,
            },
        ] {
            refused(
                &format!("a feed from {from} to {to}"),
                query(&access, ANN, what).await,
                &Error::Reset,
            )?;
        }
    }
    Ok(String::new())
}
