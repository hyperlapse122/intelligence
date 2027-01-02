//! What a publisher still owes the database: every change that was pushed is in the published
//! generation, whatever failed on the way and wherever one step ended and the next began.
use crate::fixture::{SOURCE, SOURCES};
use crate::publication::{ANN, expire, put, readers};
use crate::world::{Case, Check, Fail, Fault, Faulty, World, case, conflict, refused, same};
use futures_util::future::join_all;
use platform_identity::{Access, Body, Change, Error, Publisher};
use platform_store::{
    Keyed, Row,
    staged::{Query, What},
};
use platform_vault::Entropy;
use std::collections::BTreeMap;

pub fn cases() -> Vec<Case> {
    vec![
        case!(every_order_after_a_whole_item),
        case!(every_order_after_five_chunks),
        case!(every_order_after_six_chunks),
        case!(every_order_after_a_removal),
        case!(a_step_that_failed_is_sent_again),
        case!(a_resumed_step_has_to_be_cut_alike),
        case!(every_accepted_key_can_be_removed),
        case!(every_accepted_change_fits_a_step),
        case!(a_second_cursor_is_a_conflict),
        case!(a_body_without_all_its_chunks_is_reported),
    ]
}

/// The documented size of a chunk. Four fill a step, so five always cross one.
const CHUNK: usize = 256 * 1024;

/// A change of one key. The byte makes each version different.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Whole,
    Chunks(usize),
    Remove,
}
impl Act {
    fn change(self, key: &str, byte: u8) -> Change {
        let body = match self {
            Self::Remove => return Change::Remove(key.into()),
            Self::Whole => Body::Whole(vec![byte; 10]),
            Self::Chunks(n) => Body::Chunks(vec![vec![byte; CHUNK]; n]),
        };
        Change::Put {
            key: key.into(),
            digest: byte.to_string(),
            readers: Some("all".into()),
            size: 1,
            body,
        }
    }
    /// What a reader has to see.
    fn seen(self, byte: u8) -> Option<Seen> {
        let chunks = match self {
            Self::Remove => return None,
            Self::Whole => vec![],
            Self::Chunks(n) => (0..).zip(vec![byte; n]).collect(),
        };
        Some(Seen {
            digest: byte.to_string(),
            chunks,
        })
    }
}
/// The digest of an item, and index and first byte of each chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    digest: String,
    chunks: Vec<(i64, u8)>,
}

async fn open<'a>(
    entropy: &dyn Entropy,
    access: &'a Access<'a>,
    source: &str,
) -> Result<Publisher<'a>, Error> {
    let mut publisher = Publisher::claim(access, &SOURCE, source, 600, vec![], entropy).await?;
    while publisher.undo().await? {}
    publisher.begin().await?;
    Ok(publisher)
}
async fn query(access: &Access<'_>, source: &str, what: What) -> Result<Vec<Row>, Error> {
    let query = Query {
        collection: &SOURCE,
        space: access.space().clone(),
        source: source.into(),
        reader: Some(ANN.into()),
        what,
    };
    access.staged(query).await
}
async fn look(
    access: &Access<'_>,
    source: &str,
    generation: i64,
) -> Result<BTreeMap<String, Seen>, Error> {
    let page = What::Page {
        generation,
        after: String::new(),
        limit: 100,
    };
    let mut all = BTreeMap::new();
    for item in query(access, source, page).await? {
        let key = item.text("item_key")?.to_owned();
        let what = What::Chunks {
            generation,
            key: key.clone(),
            from: 0,
            limit: 100,
        };
        let mut chunks = Vec::new();
        for row in query(access, source, what).await? {
            let byte = row.blob("sealed")?.first().copied().unwrap_or_default();
            chunks.push((row.int("idx")?, byte));
        }
        let digest = item.text("digest")?.to_owned();
        all.insert(key, Seen { digest, chunks });
    }
    Ok(all)
}

const KINDS: [Act; 4] = [Act::Whole, Act::Chunks(5), Act::Chunks(6), Act::Remove];

/// Pushes `acts` for one key in the next generation.
async fn stage<'a>(
    entropy: &dyn Entropy,
    access: &'a Access<'a>,
    source: &str,
    acts: [Act; 3],
) -> Result<Publisher<'a>, Error> {
    let mut publisher = open(entropy, access, source).await?;
    for (byte, act) in (1..).zip(acts) {
        publisher.push(act.change("a", byte)).await?;
    }
    publisher.flush().await?;
    Ok(publisher)
}
/// Every three changes of one key in one publication, `one` and any two. The model is the last.
/// The first publisher stops, and the next one has to find room for the same rows.
async fn orders(w: &World<'_>, one: Act) -> Check {
    let job = w.rights(&w.space("orders")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    let mut wrong = Vec::new();
    // Four at a time: a Worker has little memory.
    for two in KINDS {
        let four = KINDS.map(|three| ([one, two, three], format!("{two:?} {three:?}")));
        let stops = four.iter().map(|(acts, source)| {
            let access = &access;
            async move {
                let mut first = open(w.entropy, access, source).await?;
                // In half of the orders the key is not new.
                if matches!(acts[2], Act::Whole | Act::Chunks(5)) {
                    first.push(put("a", "old")).await?;
                }
                first.publish(None).await?;
                stage(w.entropy, access, source, *acts).await.map(drop)
            }
        });
        let stopped = join_all(stops).await;
        for (_, source) in &four {
            expire(w, access.space(), source).await?;
        }
        let ends = four.iter().map(|(acts, source)| {
            let access = &access;
            async move {
                let generation = stage(w.entropy, access, source, *acts)
                    .await?
                    .publish(None)
                    .await?;
                Ok::<_, Error>(look(access, source, generation).await?.remove("a"))
            }
        });
        let ends = join_all(ends).await;
        for (((acts, _), stopped), end) in four.iter().zip(stopped).zip(ends) {
            let got = stopped.and(end);
            if got != Ok(acts[2].seen(3)) {
                wrong.push(format!("{acts:?} ends as {got:?}"));
            }
        }
    }
    if let Some(example) = wrong.first() {
        let all = wrong.len();
        return Err(Fail::Violation(format!(
            "{all} of 16 orders, such as {example}"
        )));
    }
    Ok("16 orders".into())
}
async fn every_order_after_a_whole_item(w: &World<'_>) -> Check {
    orders(w, Act::Whole).await
}
async fn every_order_after_five_chunks(w: &World<'_>) -> Check {
    orders(w, Act::Chunks(5)).await
}
async fn every_order_after_six_chunks(w: &World<'_>) -> Check {
    orders(w, Act::Chunks(6)).await
}
async fn every_order_after_a_removal(w: &World<'_>) -> Check {
    orders(w, Act::Remove).await
}

/// Fails each commit of a publication in turn. The caller pushes on and flushes again. A lost
/// removal would keep a deleted document readable.
async fn a_step_that_failed_is_sent_again(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("owed")).await?;
    let faulty = Faulty::new(w.store);
    let access = job.open(&faulty, SOURCES);
    readers(&access).await?;
    let acts = [
        ("a", Act::Chunks(5)),
        ("b", Act::Whole),
        ("c", Act::Chunks(6)),
        ("d", Act::Whole),
        ("deleted", Act::Remove),
    ];
    let want: BTreeMap<String, Seen> = (1..)
        .zip(acts)
        .filter_map(|(byte, (key, act))| Some((key.to_owned(), act.seen(byte)?)))
        .collect();
    let mut failed = 0;
    for fault in [Fault::Refuse, Fault::Cut] {
        for at in 0.. {
            let source = format!("{fault:?}{at}");
            let mut publisher = open(w.entropy, &access, &source).await?;
            publisher.push(put("deleted", "0")).await?;
            publisher.publish(None).await?;
            let mut publisher = open(w.entropy, &access, &source).await?;
            faulty.plan((0..at).map(|_| Fault::None).chain([fault]));
            for (byte, (key, act)) in (1..).zip(acts) {
                // The change is with the publisher, whether its step went out or not.
                drop(publisher.push(act.change(key, byte)).await);
            }
            let mut result = publisher.flush().await;
            if result.is_err() {
                result = publisher.flush().await;
            }
            let reached = faulty.over();
            faulty.plan([]);
            let end = match result {
                Ok(()) => publisher.publish(None).await,
                Err(error) => Err(error),
            };
            same(
                &format!("the end after {fault:?} at step {at}"),
                &end,
                &Ok(2),
            )?;
            let seen = look(&access, &source, 2).await?;
            same(&format!("items after {fault:?} at step {at}"), &seen, &want)?;
            if !reached {
                break;
            }
            failed += 1;
        }
    }
    Ok(format!("{failed} failed steps"))
}

/// A publisher continues at a stored position and sends again what had already arrived. Sealing
/// gives other bytes each time, but another length is another way to cut the content.
async fn a_resumed_step_has_to_be_cut_alike(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("cut")).await?;
    let access = job.open(w.store, SOURCES);
    let chunks = |byte, sizes: [usize; 2]| Body::Chunks(sizes.map(|n| vec![byte; n]).into());
    for (source, first, again, other) in [
        (
            "chunks",
            chunks(1, [10, 10]),
            chunks(2, [10, 10]),
            chunks(1, [9, 11]),
        ),
        (
            "whole",
            Body::Whole(vec![1; 10]),
            Body::Whole(vec![2; 10]),
            Body::Whole(vec![1; 11]),
        ),
    ] {
        let change = |body| Change::Put {
            key: "a".into(),
            digest: "1".into(),
            readers: None,
            size: 20,
            body,
        };
        let mut publisher = open(w.entropy, &access, source).await?;
        let position = publisher
            .position()
            .cloned()
            .ok_or(Fail::Broken("no position".into()))?;
        publisher.push(change(first)).await?;
        publisher.flush().await?;
        let send = async |body| {
            let position = position.clone();
            let mut next = Publisher::resume(&access, &SOURCE, source, 600, vec![], position);
            next.push(change(body)).await?;
            next.flush().await
        };
        same(
            &format!("{source} sealed again"),
            &send(again).await,
            &Ok(()),
        )?;
        let what = format!("{source} of another length");
        refused(&what, send(other).await, &conflict("version"))?;
    }
    Ok(String::new())
}

/// JSON doubles each of these keys, so a page of them is larger than one parameter.
async fn every_accepted_key_can_be_removed(w: &World<'_>) -> Check {
    let keys = || (0..1000).map(|i| format!("{}{i}", "\"".repeat(1200)));
    let mut wrong = Vec::new();
    for rows in ["added", "removed", "dead"] {
        let job = w.rights(&w.space(&format!("keys-{rows}"))).await?;
        let access = job.open(w.store, SOURCES);
        let mut publisher = open(w.entropy, &access, "s").await?;
        for key in keys() {
            publisher.push(put(&key, "1")).await?;
        }
        publisher.flush().await?;
        if rows != "added" {
            publisher.publish(None).await?;
            publisher = open(w.entropy, &access, "s").await?;
            for key in keys() {
                publisher.push(Change::Remove(key)).await?;
            }
            publisher.flush().await?;
        }
        let end = if rows == "dead" {
            publisher.publish(None).await?;
            let mut collector =
                Publisher::claim(&access, &SOURCE, "s", 600, vec![], w.entropy).await?;
            collector.raise_floor(2).await?;
            async {
                while collector.sweep().await? {}
                Ok(())
            }
            .await
        } else {
            expire(w, access.space(), "s").await?;
            open(w.entropy, &access, "s").await.map(drop)
        };
        if let Err(error) = end {
            wrong.push(format!("{rows}: {error}"));
        }
    }
    same("keys that stay", &wrong, &vec![])?;
    Ok("added, removed and dead rows".into())
}

/// The source is in every row, and JSON makes it up to six times as long.
async fn every_accepted_change_fits_a_step(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("fits")).await?;
    let access = job.open(w.store, SOURCES);
    for (source, key) in [
        ("\u{1}".repeat(1500), String::new()),
        ("\"".repeat(1250), "\"".repeat(650)),
    ] {
        let mut publisher = open(w.entropy, &access, &source).await?;
        for i in 0..1001 {
            let pushed = publisher.push(put(&format!("{key}{i}"), "1")).await;
            same(&format!("change {i}"), &pushed, &Ok(()))?;
        }
        same("the publication", &publisher.publish(None).await, &Ok(1))?;
    }
    Ok("2 sources".into())
}

async fn a_second_cursor_is_a_conflict(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("cursor")).await?;
    let access = job.open(w.store, SOURCES);
    let mut publisher = open(w.entropy, &access, "s").await?;
    publisher.push(put("a", "1")).await?;
    publisher.flush().await?;
    let position = publisher
        .position()
        .cloned()
        .ok_or(Fail::Broken("no position".into()))?;
    let publish = |cursor: Option<&[u8]>| {
        let position = position.clone();
        let resumed = Publisher::resume(&access, &SOURCE, "s", 600, vec![], position);
        resumed.publish(cursor.map(Into::into))
    };
    same("the publication", &publish(Some(b"one")).await?, &1)?;
    same("its repetition", &publish(Some(b"one")).await?, &1)?;
    for other in [Some(b"two".as_slice()), None] {
        let result = publish(other).await;
        refused("another cursor", result, &conflict("lease"))?;
    }
    let head = access
        .one(Keyed::one(SOURCE.head_key(access.space(), "s")))
        .await?;
    let head = head.ok_or(Fail::Broken("no head".into()))?;
    same("the cursor", &head.blob("sealed")?, &b"one".as_slice())?;
    Ok("only the same cursor counts as a repetition".into())
}

/// A process dies in the middle of a large item, and another one publishes what is there.
async fn a_body_without_all_its_chunks_is_reported(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("short")).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    let mut publisher = open(w.entropy, &access, "s").await?;
    let mut position = publisher
        .position()
        .cloned()
        .ok_or(Fail::Broken("no position".into()))?;
    publisher.push(Act::Chunks(5).change("a", 1)).await?;
    let unfinished = publisher.position().cloned();
    drop(publisher);
    position.step += 1;
    let next = Publisher::resume(&access, &SOURCE, "s", 600, vec![], position);
    next.publish(None).await?;
    for (from, limit) in [(0, 100), (3, 2), (4, 1)] {
        let what = What::Chunks {
            generation: 1,
            key: "a".into(),
            from,
            limit,
        };
        let rows = query(&access, "s", what).await;
        refused("4 of 5 chunks", rows, &Error::Incomplete)?;
    }
    let what = What::Chunks {
        generation: 1,
        key: "a".into(),
        from: 0,
        limit: 4,
    };
    same("whole pages", &query(&access, "s", what).await?.len(), &4)?;
    same("the place to store halfway", &unfinished, &None)?;
    Ok(String::new())
}
