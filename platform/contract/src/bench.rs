//! The largest publications, with the time of every call.
use crate::fixture::{NOTES, SOURCE, SOURCES, note};
use crate::imports;
use crate::publication::{ANN, query, readers};
use crate::world::{Case, Check, Fail, Metered, World, case, same};
use platform_identity::{Access, Body, Change, Intent, Publisher};
use platform_store::{Keyed, Plan, Row, limits, staged::What};

pub fn cases() -> Vec<Case> {
    vec![
        case!(bench_small_calls),
        case!(bench_largest_batch),
        case!(bench_100000_items),
        case!(bench_256_mib),
        case!(bench_import),
    ]
}
const ITEMS: usize = 100_000;

fn bytes(seed: usize, size: usize) -> Vec<u8> {
    (0..size).map(|i| (i * 7 + seed * 13) as u8).collect()
}
async fn stage(publisher: &mut Publisher<'_>, digest: &str) -> Result<(), Fail> {
    for i in 0..ITEMS {
        publisher
            .push(Change::Put {
                key: format!("{i:06}"),
                digest: digest.into(),
                readers: Some("all".into()),
                size: 200,
                body: Body::Whole(bytes(i, 200)),
            })
            .await?;
    }
    Ok(publisher.flush().await?)
}
async fn open<'a>(
    w: &World<'_>,
    access: &'a Access<'a>,
    seconds: u32,
) -> Result<Publisher<'a>, Fail> {
    Ok(Publisher::claim(access, &SOURCE, "s", seconds, vec![], w.entropy).await?)
}

async fn bench_100000_items(w: &World<'_>) -> Check {
    let meter = Metered::new(w);
    let job = w.rights(&w.space("bench")).await?;
    let access = job.open(&meter, SOURCES);
    readers(&access).await?;
    let mut out = Vec::new();

    let mut publisher = open(w, &access, 600).await?;
    publisher.begin().await?;
    meter.report("");
    stage(&mut publisher, "1").await?;
    out.push(meter.report("stage 100,000 items"));
    publisher.publish(None).await?;
    out.push(meter.report("publish them"));

    // A second publisher dies after everything is staged.
    let mut publisher = open(w, &access, 20).await?;
    publisher.begin().await?;
    meter.report("");
    stage(&mut publisher, "2").await?;
    out.push(meter.report("stage a replacement of all"));
    drop(publisher);
    (w.pause)(20_100).await;
    let mut publisher = open(w, &access, 600).await?;
    meter.report("");
    while publisher.undo().await? {}
    out.push(meter.report("undo it"));
    publisher.begin().await?;
    stage(&mut publisher, "3").await?;
    meter.report("");
    publisher.publish(None).await?;
    out.push(meter.report("publish the next one"));

    let (mut count, mut after) = (0, String::new());
    loop {
        let limit = 1000;
        let rows = query(
            &access,
            ANN,
            What::Page {
                generation: 2,
                after,
                limit,
            },
        )
        .await?;
        count += rows.len();
        let Some(last) = rows.last() else { break };
        after = last.text("item_key")?.into();
    }
    same("items", &count, &ITEMS)?;
    out.push(meter.report("read all keys"));

    let mut collector = open(w, &access, 600).await?;
    collector.raise_floor(2).await?;
    meter.report("");
    while collector.sweep().await? {}
    out.push(meter.report("collect the first generation"));
    Ok(out.join("\n"))
}

async fn bench_256_mib(w: &World<'_>) -> Check {
    let meter = Metered::new(w);
    let job = w.rights(&w.space("mib")).await?;
    let access = job.open(&meter, SOURCES);
    readers(&access).await?;
    let mut publisher = open(w, &access, 600).await?;
    publisher.begin().await?;
    meter.report("");
    for i in 0..64 {
        publisher
            .push(Change::Put {
                key: format!("{i:03}"),
                digest: "1".into(),
                readers: Some("all".into()),
                size: 4 << 20,
                body: Body::Chunks((0..16).map(|c| bytes(i + c, 256 * 1024)).collect()),
            })
            .await?;
    }
    publisher.flush().await?;
    let staged = meter.report("stage 64 items of 4 MiB");
    publisher.publish(None).await?;
    Ok(format!("{staged}\n{}", meter.report("publish them")))
}

async fn bench_import(w: &World<'_>) -> Check {
    let meter = Metered::new(w);
    let job = w.rights(&w.space("records")).await?;
    let access = job.open(&meter, NOTES);
    let mut out = Vec::new();
    for (name, head) in [("a", 0), ("b", 1), ("c", 2), ("d", 3), ("e", 4)] {
        if head < 2 {
            meter.report("");
            imports::stage(&access, name, 500, 64 * 1024).await?;
            out.push(meter.report("stage 500 records of 64 KiB"));
        }
        imports::import(&access, name, head, 500, |_| head).await?;
        let what = if head == 0 { "insert" } else { "replace" };
        out.push(meter.report(&format!("{what} 500 records")));
    }
    Ok(out.join("\n"))
}

async fn bench_small_calls(w: &World<'_>) -> Check {
    let meter = Metered::new(w);
    let job = w.rights(&w.space("small")).await?;
    let access = job.open(&meter, NOTES);
    let key = note(&access, "a");
    let insert = Plan::new().insert(key.clone(), Row::new());
    access.commit(insert, Intent::Step).await?;
    meter.report("");
    for version in 1..=50 {
        let plan = Plan::new().update(key.clone(), version, Row::new().set("number", version));
        access.commit(plan, Intent::Step).await?;
        access.one(Keyed::one(key.clone())).await?;
    }
    Ok(meter.report("one row, 50 times"))
}

/// Four rows of almost 2 MB are almost the 8 MB of one batch.
async fn bench_largest_batch(w: &World<'_>) -> Check {
    let meter = Metered::new(w);
    let job = w.rights(&w.space("batch")).await?;
    let access = job.open(&meter, NOTES);
    let row = Row::new().set("sealed", vec![7_u8; limits::ROW_BYTES / 4 * 3 - 1500]);
    for round in 0..5 {
        let plan = (0..4).fold(Plan::new(), |plan, i| {
            plan.insert(note(&access, &format!("{round}-{i}")), row.clone())
        });
        access.commit(plan, Intent::Step).await?;
    }
    Ok(meter.report("four rows of 2 MB, 5 times"))
}
