//! Imports: bodies are stored first, and one commit moves all references.
use crate::fixture::{BODY, NOTES, RECORD, RECORD_HEAD};
use crate::world::{Case, Check, Fail, Fault, Faulty, World, case, conflict, refused, same};
use futures_util::future::join;
use platform_identity::{Access, Error, Intent, Receipt};
use platform_store::{Key, Keyed, Plan, Row};

pub fn cases() -> Vec<Case> {
    vec![
        case!(the_largest_import_arrives_at_once),
        case!(one_wrong_record_stops_all_500, without "version"),
        case!(two_imports_race, without "version"),
        case!(an_edit_races_an_import, without "version"),
        case!(an_import_survives_a_lost_reply),
    ]
}
/// Records of 64 KiB: 20 make about 1.7 MB of base64, which is one statement.
const PER_COMMIT: usize = 20;

fn body(access: &Access<'_>, import: &str, i: usize) -> Key {
    Key::new(&BODY, access.space(), [format!("{import}-{i:03}")])
}
fn record(access: &Access<'_>, i: usize) -> Key {
    Key::new(&RECORD, access.space(), [format!("r{i:03}")])
}
fn person(access: &Access<'_>) -> Key {
    Key::new(&RECORD_HEAD, access.space(), ["head"])
}
/// Stores the bodies. Nobody sees them before the import.
pub async fn stage(
    access: &Access<'_>,
    import: &str,
    count: usize,
    size: usize,
) -> Result<(), Error> {
    for from in (0..count).step_by(PER_COMMIT) {
        let plan = (from..count.min(from + PER_COMMIT)).fold(Plan::new(), |plan, i| {
            let bytes = (0..size).map(|at| (at * 31 + i) as u8).collect::<Vec<_>>();
            plan.insert(body(access, import, i), Row::new().set("sealed", bytes))
        });
        access.commit(plan, Intent::Step).await?;
    }
    Ok(())
}
fn reference(import: &str, i: usize) -> Row {
    Row::new()
        .set("digest", import)
        .set("body", format!("{import}-{i:03}"))
}
/// Record `i` must be at `versions(i)`, 0 means that it is new.
pub async fn import(
    access: &Access<'_>,
    name: &str,
    head: i64,
    count: usize,
    versions: impl Fn(usize) -> i64,
) -> Result<Receipt, Error> {
    let mut plan = match head {
        0 => Plan::new().insert(person(access), Row::new()),
        _ => Plan::new().update(person(access), head, Row::new()),
    };
    for i in 0..count {
        plan = match versions(i) {
            0 => plan.insert(record(access, i), reference(name, i)),
            version => plan.update(record(access, i), version, reference(name, i)),
        };
    }
    let (id, digest) = (name.into(), name.into());
    let action = "import";
    let intent = Intent::Request { id, digest, action };
    access.commit(plan, intent).await
}
/// The head version and how many records each import wrote.
async fn state(access: &Access<'_>) -> Result<(i64, Vec<(String, usize)>), Fail> {
    let all = Keyed::first(Key::new(&RECORD, access.space(), [] as [&str; 0]), 1000);
    let rows = access.read(vec![Keyed::one(person(access)), all]).await?;
    let head = rows[0].first().map_or(Ok(0), Row::version)?;
    let mut counts = Vec::<(String, usize)>::new();
    for row in &rows[1] {
        let import = row.text("digest")?;
        match counts.iter_mut().find(|(name, _)| name == import) {
            Some((_, n)) => *n += 1,
            None => counts.push((import.into(), 1)),
        }
    }
    counts.sort();
    Ok((head, counts))
}
fn all(name: &str, n: usize) -> (String, usize) {
    (name.into(), n)
}

async fn the_largest_import_arrives_at_once(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("import")).await?;
    let access = job.open(w.store, NOTES);
    stage(&access, "a", 500, 64 * 1024).await?;
    same(
        "records after staging",
        &state(&access).await?,
        &(0, vec![]),
    )?;
    import(&access, "a", 0, 500, |_| 0).await?;
    same("records", &state(&access).await?, &(1, vec![all("a", 500)]))?;
    // And again over the same 500 records.
    import(&access, "b", 1, 500, |_| 1).await?;
    same("records", &state(&access).await?, &(2, vec![all("b", 500)]))?;
    let row = access.one(Keyed::one(body(&access, "a", 499))).await?;
    let size = row.map(|r| r.blob("sealed").map(<[u8]>::len)).transpose()?;
    same("the last body", &size, &Some(64 * 1024))?;
    Ok("500 records of 64 KiB, new and replaced".into())
}

async fn one_wrong_record_stops_all_500(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("wrong")).await?;
    let access = job.open(w.store, NOTES);
    import(&access, "a", 0, 300, |_| 0).await?;
    let versions = |i| match i {
        0..299 => 1,
        299 => 7,
        _ => 0,
    };
    refused(
        "an import",
        import(&access, "b", 1, 500, versions).await,
        &conflict("version"),
    )?;
    same("records", &state(&access).await?, &(1, vec![all("a", 300)]))?;
    import(&access, "b", 1, 500, |i| i64::from(i < 300)).await?;
    same("records", &state(&access).await?, &(2, vec![all("b", 500)]))?;
    Ok("nothing with 1 wrong version, then 300 updates and 200 inserts".into())
}

/// Exactly one result is a success and the other one lost on a version.
fn winner(a: Result<Receipt, Error>, b: Result<Receipt, Error>) -> Result<bool, Fail> {
    same("winners", &(u8::from(a.is_ok()) + u8::from(b.is_ok())), &1)?;
    let won = a.is_ok();
    refused("the loser", if won { b } else { a }, &conflict("version"))?;
    Ok(won)
}

async fn two_imports_race(w: &World<'_>) -> Check {
    for round in 0..10 {
        let job = w.rights(&w.space(&format!("race{round}"))).await?;
        let access = job.open(w.store, NOTES);
        import(&access, "seed", 0, 40, |_| 0).await?;
        let (a, b) = join(
            import(&access, "a", 1, 40, |_| 1),
            import(&access, "b", 1, 30, |_| 1),
        )
        .await;
        let want = if winner(a, b)? {
            vec![all("a", 40)]
        } else {
            vec![all("b", 30), all("seed", 10)]
        };
        same("records", &state(&access).await?, &(2, want))?;
    }
    Ok("10 races, one winner each".into())
}

async fn an_edit_races_an_import(w: &World<'_>) -> Check {
    for round in 0..10 {
        let job = w.rights(&w.space(&format!("edit{round}"))).await?;
        let access = job.open(w.store, NOTES);
        import(&access, "seed", 0, 40, |_| 0).await?;
        // The edited record is not part of the import. The head makes them meet.
        let plan = Plan::new().update(person(&access), 1, Row::new()).update(
            record(&access, 35),
            1,
            reference("edit", 35),
        );
        let edit = access.commit(plan, Intent::Step);
        let (a, b) = join(import(&access, "a", 1, 30, |_| 1), edit).await;
        let want = if winner(a, b)? {
            vec![all("a", 30), all("seed", 10)]
        } else {
            vec![all("edit", 1), all("seed", 39)]
        };
        same("records", &state(&access).await?, &(2, want))?;
    }
    Ok("10 races, one winner each".into())
}

async fn an_import_survives_a_lost_reply(w: &World<'_>) -> Check {
    let job = w.rights(&w.space("relost")).await?;
    let lossy = Faulty::new(w.store);
    lossy.plan([Fault::Lose]);
    let access = job.open(&lossy, NOTES);
    same(
        "replayed",
        &import(&access, "a", 0, 500, |_| 0).await?.replayed,
        &true,
    )?;
    same(
        "replayed",
        &import(&access, "a", 0, 500, |_| 0).await?.replayed,
        &true,
    )?;
    same("records", &state(&access).await?, &(1, vec![all("a", 500)]))?;
    Ok("the lost reply and a repetition find the receipt".into())
}
