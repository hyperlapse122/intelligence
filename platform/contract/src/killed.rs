//! Around a process that the runner kills while it stages.
use crate::fixture::{SOURCE, SOURCES, TASK, WATCH, rights};
use crate::publication::{ANN, View, claim, head, put, readers, view};
use crate::world::{Case, Check, Fail, World, case, same};
use platform_identity::{Access, Publisher};
use platform_store::{Keyed, Space};

pub fn cases() -> Vec<Case> {
    vec![
        case!(stage_until_killed),
        case!(staged_when_killed),
        case!(recover_after_the_kill),
    ]
}
/// Shared by the three parts, so each run needs its own database.
fn space() -> Space {
    Space::new("killed")
}

async fn stage_until_killed(w: &World<'_>) -> Check {
    let job = w.rights(&space()).await?;
    let access = job.open(w.store, SOURCES);
    readers(&access).await?;
    let mut publisher = claim(w.entropy, &access).await?;
    publisher.begin().await?;
    publisher.push(put("a", "1")).await?;
    publisher.publish(None).await?;
    // Killed in here. A lease of 2 s ends soon after.
    let mut publisher = Publisher::claim(&access, &SOURCE, "s", 2, vec![], w.entropy).await?;
    publisher.begin().await?;
    for i in 0..1_000_000 {
        publisher
            .push(put(&format!("{:04}", i % 5000), &format!("{i}")))
            .await?;
        if i % 100 == 99 {
            publisher.flush().await?;
        }
    }
    Err(Fail::Broken("nobody killed this process".into()))
}
async fn stage_version(access: &Access<'_>) -> Result<i64, Fail> {
    let key = SOURCE.stage_key(access.space(), "s");
    let row = access.one(Keyed::one(key)).await?;
    Ok(row.map_or(Ok(0), |r| r.version())?)
}
async fn staged_when_killed(w: &World<'_>) -> Check {
    let mut look = [0; 8];
    w.entropy.fill(&mut look)?;
    let job = rights(
        w.store,
        &space(),
        &format!("{}", u64::from_be_bytes(look)),
        &WATCH,
    )
    .await?;
    let steps = stage_version(&job.open(w.store, SOURCES)).await?;
    if steps < 10 {
        return Err(Fail::Broken(format!("only {steps} steps so far")));
    }
    Ok(format!("{steps} steps"))
}
async fn recover_after_the_kill(w: &World<'_>) -> Check {
    let job = rights(w.store, &space(), "recover", &TASK).await?;
    let access = job.open(w.store, SOURCES);
    let steps = stage_version(&access).await?;
    let old = View::from([("a".into(), "1".into())]);
    same(
        "the view",
        &view(&access, ANN, head(&access).await?, 10).await?,
        &old,
    )?;
    let mut tries = 0;
    let mut publisher = loop {
        match claim(w.entropy, &access).await {
            Ok(publisher) => break publisher,
            Err(_) if tries < 50 => (w.pause)(100).await,
            Err(error) => return Err(error.into()),
        }
        tries += 1;
    };
    while publisher.undo().await? {}
    publisher.begin().await?;
    publisher.push(put("b", "2")).await?;
    same("the generation", &publisher.publish(None).await?, &2)?;
    let new = View::from([("a".into(), "1".into()), ("b".into(), "2".into())]);
    same("the view", &view(&access, ANN, 2, 10).await?, &new)?;
    Ok(format!("undid {steps} steps of the killed process"))
}
