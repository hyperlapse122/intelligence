//! What the stored rows of a run give away and who can change them. Both hosts run `sealed.mjs`
//! for the same rules over HTTP.
use super::*;
use sea_orm::{Database, DatabaseConnection, Statement};
use serde_json::json;

async fn database() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for (_, sql) in crate::d1_migrations() {
        db.execute_unprepared(&sql).await.unwrap();
    }
    db
}
fn seal(letter: &str) -> Seal {
    Seal::parse(&letter.repeat(43)).unwrap()
}
fn run(goal: &str) -> Run {
    Run::new(goal.into()).unwrap()
}
fn answer(text: &str) -> Command {
    Command::Model {
        response: json!({"choices":[{"message":{"content":text}}]}),
    }
}
async fn text(db: &DatabaseConnection, sql: &str) -> Option<String> {
    let statement = Statement::from_string(DbBackend::Sqlite, sql);
    let row = db.query_one(statement).await.unwrap()?;
    row.try_get_by_index(0).unwrap()
}
async fn is_unreadable(runs: &Runs<'_, DatabaseConnection>, id: &str, seal: Option<&Seal>) -> bool {
    matches!(runs.load(id, seal).await, Err(Unreadable::Key))
}

#[tokio::test]
async fn sealed_state_opens_only_in_its_space_run_and_version() {
    let db = database().await;
    let (alice, bob) = (Runs::new(&db, "notes_alice"), Runs::new(&db, "notes_bob"));
    let key = seal("A");
    for (runs, id) in [(&alice, "one"), (&alice, "two"), (&bob, "one")] {
        let goal = run("secret goal");
        let created = runs.create(id, Some(&key), &goal, None);
        assert_eq!(created.await.unwrap(), Created::New);
    }
    let stored = text(&db, "SELECT group_concat(state) FROM runs")
        .await
        .unwrap();
    assert!(!stored.contains("secret") && !stored.contains("Ready"));

    assert!(is_unreadable(&alice, "one", Some(&seal("E"))).await);
    assert!(is_unreadable(&alice, "one", None).await);
    // The same key and a copied row still do not open another run.
    for target in [
        "tenant='notes_alice' AND id='two'",
        "tenant='notes_bob' AND id='one'",
    ] {
        db.execute_unprepared(&format!(
            "UPDATE runs SET state=(SELECT state FROM runs WHERE tenant='notes_alice' AND id='one') WHERE {target}"
        ))
        .await
        .unwrap();
    }
    assert!(is_unreadable(&alice, "two", Some(&key)).await);
    assert!(is_unreadable(&bob, "one", Some(&key)).await);

    let old = text(
        &db,
        "SELECT state FROM runs WHERE tenant='notes_alice' AND id='one'",
    )
    .await;
    let mut saved = alice.load("one", Some(&key)).await.unwrap().unwrap();
    saved.run.apply(Command::Cancel).unwrap();
    let edited = alice.edit("one", 0, Some(&key), &saved.run).await;
    assert_eq!(edited.unwrap(), Some(1));
    let bobs = text(
        &db,
        "SELECT CAST(version AS text) FROM runs WHERE tenant='notes_bob'",
    );
    assert_eq!(bobs.await.as_deref(), Some("0"));
    db.execute_unprepared(&format!(
        "UPDATE runs SET state='{}' WHERE tenant='notes_alice' AND id='one'",
        old.unwrap()
    ))
    .await
    .unwrap();
    assert!(is_unreadable(&alice, "one", Some(&key)).await);
}

#[tokio::test]
async fn a_forged_readable_run_is_not_accepted_for_a_sealed_one() {
    let db = database().await;
    let alice = Runs::new(&db, "notes_alice");
    let key = seal("A");
    alice
        .create("one", Some(&key), &run("goal"), None)
        .await
        .unwrap();
    let forged = serde_json::to_string(&run("forged"))
        .unwrap()
        .replace('\'', "''");
    db.execute_unprepared(&format!("UPDATE runs SET state='{forged}'"))
        .await
        .unwrap();
    assert!(is_unreadable(&alice, "one", Some(&key)).await);
}

#[tokio::test]
async fn one_host_works_on_a_step_and_only_it_saves_the_result() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let key = Some(seal("A"));
    let key = key.as_ref();
    let mut ready = run("goal");
    runs.create("one", key, &ready, None).await.unwrap();
    let claim = runs.claim("one", 0, key, &ready).await.unwrap().unwrap();
    assert!(runs.claim("one", 1, key, &ready).await.unwrap().is_none());
    assert_eq!(runs.edit("one", 1, key, &ready).await.unwrap(), None);
    let saved = runs.load("one", key).await.unwrap().unwrap();
    assert!(matches!(saved.run.status, Status::Running));

    // The host is gone. The step may have run, so it is not offered again by itself.
    db.execute_unprepared("UPDATE runs SET lease_until=unixepoch()-1")
        .await
        .unwrap();
    let mut lost = runs.load("one", key).await.unwrap().unwrap();
    assert!(matches!(lost.run.status, Status::Unknown));
    assert!(lost.run.effect().is_none());
    lost.run.apply(Command::Retry).unwrap();
    assert_eq!(runs.edit("one", 1, key, &lost.run).await.unwrap(), Some(2));
    let second = runs.claim("one", 2, key, &lost.run).await.unwrap().unwrap();
    ready.apply(answer("late")).unwrap();
    assert_eq!(
        runs.complete("one", &claim, key, &ready).await.unwrap(),
        None
    );
    lost.run.apply(answer("new")).unwrap();
    assert_eq!(
        runs.complete("one", &second, key, &lost.run).await.unwrap(),
        Some(4)
    );
}

#[tokio::test]
async fn a_late_result_is_saved_while_nobody_decided() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let key = seal("A");
    let mut ready = run("goal");
    runs.create("one", Some(&key), &ready, None).await.unwrap();
    let claim = runs
        .claim("one", 0, Some(&key), &ready)
        .await
        .unwrap()
        .unwrap();
    db.execute_unprepared("UPDATE runs SET lease_until=unixepoch()-1")
        .await
        .unwrap();
    ready.apply(answer("late")).unwrap();
    let saved = runs.complete("one", &claim, Some(&key), &ready).await;
    assert_eq!(saved.unwrap(), Some(2));
}

#[tokio::test]
async fn a_deleted_run_leaves_only_its_id_and_cannot_come_back() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let key = Some(seal("A"));
    let key = key.as_ref();
    let mut ready = run("goal");
    runs.create("one", key, &ready, None).await.unwrap();
    runs.inbox()
        .enqueue("one", "m1", "secret message", key)
        .await
        .unwrap();
    assert_eq!(
        runs.inbox().next("one", 0, key).await.unwrap().as_deref(),
        Some("secret message")
    );
    assert!(runs.inbox().next("one", 0, Some(&seal("E"))).await.is_err());
    let content = text(&db, "SELECT content FROM run_inbox").await.unwrap();
    assert!(!content.contains("secret"));

    let claim = runs.claim("one", 0, key, &ready).await.unwrap().unwrap();
    assert!(!runs.delete("one", 0).await.unwrap());
    assert!(runs.delete("one", 1).await.unwrap());
    ready.apply(answer("late")).unwrap();
    assert_eq!(
        runs.complete("one", &claim, key, &ready).await.unwrap(),
        None
    );
    assert!(runs.load("one", key).await.unwrap().is_none());
    assert!(text(&db, "SELECT content FROM run_inbox").await.is_none());
    assert!(
        runs.inbox()
            .enqueue("one", "m2", "late", key)
            .await
            .is_err()
    );
    assert_eq!(
        runs.create("one", key, &ready, None).await.unwrap(),
        Created::Deleted
    );
}

#[tokio::test]
async fn abandoned_runs_expire_and_used_ones_stay() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let key = Some(seal("A"));
    let key = key.as_ref();
    let ready = run("goal");
    for id in ["left", "used"] {
        runs.create(id, key, &ready, None).await.unwrap();
        runs.inbox()
            .enqueue(id, "m1", "message", key)
            .await
            .unwrap();
    }
    let day = "SELECT CAST((min(expires)-unixepoch()+30)/3600 AS text) FROM runs";
    assert_eq!(text(&db, day).await.as_deref(), Some("24"));
    db.execute_unprepared("UPDATE runs SET expires=unixepoch()+5")
        .await
        .unwrap();
    runs.edit("used", 0, key, &ready).await.unwrap().unwrap();
    let renewed = format!("{day} WHERE id='used'");
    assert_eq!(text(&db, &renewed).await.as_deref(), Some("24"));
    db.execute_unprepared("UPDATE runs SET expires=unixepoch()-1 WHERE id='left'")
        .await
        .unwrap();
    // Gone for the app at once, and from the disk with the next sweep.
    assert!(runs.load("left", key).await.unwrap().is_none());
    assert_eq!(runs.edit("left", 0, key, &ready).await.unwrap(), None);
    expire(&db).await.unwrap();
    for table in [
        "SELECT group_concat(id) FROM runs",
        "SELECT group_concat(run_id) FROM run_inbox",
    ] {
        assert_eq!(text(&db, table).await.as_deref(), Some("used"));
    }
    assert_eq!(
        runs.create("left", key, &ready, None).await.unwrap(),
        Created::Deleted
    );
}
