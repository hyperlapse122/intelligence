//! What the stored rows of a run give away and who can change them. Both hosts run `sealed.mjs`
//! for the same rules over HTTP.
use super::*;
use intelligence_core::provider::End;
use sea_orm::{Database, DatabaseConnection, ExecResult, QueryResult, Statement};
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
        reply: End::Answered(json!({"content":text})).into(),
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
    assert_eq!(runs.delete("one", 0).await.unwrap(), Removed::Changed);
    assert!(text(&db, "SELECT content FROM run_inbox").await.is_some());
    assert_eq!(runs.delete("one", 1).await.unwrap(), Removed::Run);
    let left = "SELECT state FROM runs WHERE version=1 AND session IS NULL";
    assert!(text(&db, left).await.is_none());
    assert_eq!(runs.delete("one", 1).await.unwrap(), Removed::Missing);
    assert_eq!(runs.delete("two", 1).await.unwrap(), Removed::Missing);
    ready.apply(answer("late")).unwrap();
    assert_eq!(
        runs.complete("one", &claim, key, &ready).await.unwrap(),
        None
    );
    assert!(runs.load("one", key).await.unwrap().is_none());
    assert!(text(&db, "SELECT content FROM run_inbox").await.is_none());
    let late = runs.inbox().enqueue("one", "m2", "late", key).await;
    assert_eq!(late.unwrap(), None);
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
        "SELECT group_concat(id) FROM runs WHERE state IS NOT NULL",
        "SELECT group_concat(run_id) FROM run_inbox",
    ] {
        assert_eq!(text(&db, table).await.as_deref(), Some("used"));
    }
    assert_eq!(
        runs.create("left", key, &ready, None).await.unwrap(),
        Created::Deleted
    );
}

/// Ends one more run after each statement, as if its time had come between two of them.
struct Ending<'a> {
    db: &'a DatabaseConnection,
    ended: std::sync::atomic::AtomicUsize,
}
impl Ending<'_> {
    async fn end_next(&self) {
        let next = self
            .ended
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let sql = format!("UPDATE runs SET expires=1 WHERE id='run{next}'");
        self.db.execute_unprepared(&sql).await.unwrap();
    }
}
#[async_trait::async_trait]
impl ConnectionTrait for Ending<'_> {
    fn get_database_backend(&self) -> DbBackend {
        self.db.get_database_backend()
    }
    async fn execute(&self, statement: Statement) -> Result<ExecResult, DbErr> {
        let result = self.db.execute(statement).await;
        self.end_next().await;
        result
    }
    async fn execute_unprepared(&self, sql: &str) -> Result<ExecResult, DbErr> {
        self.db.execute_unprepared(sql).await
    }
    async fn query_one(&self, statement: Statement) -> Result<Option<QueryResult>, DbErr> {
        self.db.query_one(statement).await
    }
    async fn query_all(&self, statement: Statement) -> Result<Vec<QueryResult>, DbErr> {
        self.db.query_all(statement).await
    }
}

#[tokio::test]
async fn a_run_that_ends_during_a_removal_keeps_its_id_used() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let key = seal("A");
    let ids: Vec<String> = (0..6).map(|index| format!("run{index}")).collect();
    for id in &ids {
        let created = runs.create(id, Some(&key), &run("goal"), None).await;
        assert_eq!(created.unwrap(), Created::New);
    }
    let ending = Ending {
        db: &db,
        ended: 0.into(),
    };
    for _ in 0..3 {
        expire(&ending).await.unwrap();
    }
    db.execute_unprepared("UPDATE runs SET expires=1 WHERE expires<unixepoch()+100000")
        .await
        .unwrap();
    for id in &ids {
        let again = runs.create(id, Some(&key), &run("goal"), None).await;
        assert_eq!(again.unwrap(), Created::Deleted, "{id}");
    }
}

#[tokio::test]
async fn an_accepted_message_keeps_its_run_and_a_late_one_is_refused() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let key = Some(seal("A"));
    let key = key.as_ref();
    runs.create("one", key, &run("goal"), None).await.unwrap();
    let end = async |sql: &str| {
        let sql = format!("UPDATE runs SET expires={sql}");
        db.execute_unprepared(&sql).await.unwrap();
    };
    let hours = "SELECT CAST((expires-unixepoch()+30)/3600 AS text) FROM runs";
    // A repeated message is accepted again.
    for _ in 0..2 {
        end("unixepoch()+60").await;
        let accepted = runs.inbox().enqueue("one", "m1", "message", key).await;
        assert_eq!(accepted.unwrap(), Some(0));
        assert_eq!(text(&db, hours).await.as_deref(), Some("24"));
    }
    end("unixepoch()+60").await;
    let refused = runs.inbox().enqueue("one", "m1", "changed", key).await;
    assert_eq!(refused.unwrap(), None);
    assert_eq!(text(&db, hours).await.as_deref(), Some("0"));

    end("1").await;
    for message in ["m1", "m2"] {
        let late = runs.inbox().enqueue("one", message, "message", key).await;
        assert_eq!(late.unwrap(), None);
    }
    let messages = "SELECT CAST(count(*) AS text) FROM run_inbox";
    assert_eq!(text(&db, messages).await.as_deref(), Some("1"));
}

#[tokio::test]
async fn a_used_id_is_free_again_after_its_time() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let ready = run("goal");
    runs.create("one", None, &ready, None).await.unwrap();
    runs.delete("one", 0).await.unwrap();
    let days = "SELECT CAST((expires-unixepoch()+30)/86400 AS text) FROM runs";
    assert_eq!(text(&db, days).await.as_deref(), Some("30"));
    expire(&db).await.unwrap();
    let again = runs.create("one", None, &ready, None).await;
    assert_eq!(again.unwrap(), Created::Deleted);
    db.execute_unprepared("UPDATE runs SET expires=1")
        .await
        .unwrap();
    expire(&db).await.unwrap();
    let again = runs.create("one", None, &ready, None).await;
    assert_eq!(again.unwrap(), Created::New);
}

#[tokio::test]
async fn a_delete_that_stopped_early_is_finished_by_another_one() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    let ready = run("goal");
    let messages = "SELECT CAST(count(*) AS text) FROM run_inbox";
    for id in ["one", "two"] {
        runs.create(id, None, &ready, Some("chat")).await.unwrap();
        let queued = runs.inbox().enqueue(id, "m1", "message", None).await;
        assert_eq!(queued.unwrap(), Some(0));
    }
    db.execute_unprepared("UPDATE runs SET state=NULL")
        .await
        .unwrap();
    let turn = Removed::Turn {
        session: "chat".into(),
    };
    assert_eq!(runs.delete("one", 0).await.unwrap(), turn);
    assert_eq!(text(&db, messages).await.as_deref(), Some("1"));
    // Nobody repeats the other one.
    expire(&db).await.unwrap();
    assert_eq!(text(&db, messages).await.as_deref(), Some("0"));
}

#[tokio::test]
async fn a_delete_erases_an_expired_run_at_once() {
    let db = database().await;
    let runs = Runs::new(&db, "notes_alice");
    runs.create("one", None, &run("goal"), None).await.unwrap();
    db.execute_unprepared("UPDATE runs SET expires=1, version=3")
        .await
        .unwrap();
    assert_eq!(runs.delete("one", 0).await.unwrap(), Removed::Run);
    assert!(text(&db, "SELECT state FROM runs").await.is_none());
}
