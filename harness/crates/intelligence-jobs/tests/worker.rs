use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use harness_client::{Client, Signer};
use intelligence_jobs::{Budget, jobs::Terms, worker::Worker};
use serde_json::{Value, json};
use sqlx::{Row, postgres::PgPoolOptions};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Notify;

type Runs = Arc<Mutex<HashMap<String, (String, bool)>>>;
async fn create(
    Path(id): Path<String>,
    State(runs): State<Runs>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let goal = body["goal"].as_str().unwrap();
    if goal == "upstream failure" {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})));
    }
    let mut map = runs.lock().unwrap();
    if map.contains_key(&id) {
        return (StatusCode::CONFLICT, Json(json!({})));
    }
    let goal = goal.to_owned();
    map.insert(id, (goal.clone(), false));
    (StatusCode::CREATED, Json(view(&goal, false)))
}
async fn read(Path(id): Path<String>, State(runs): State<Runs>) -> (StatusCode, Json<Value>) {
    match runs.lock().unwrap().get(&id) {
        Some((goal, _)) if goal == "external" => {
            let mut v = view(goal, false);
            v["run"]["status"] = json!("External");
            (StatusCode::OK, Json(v))
        }
        Some((goal, done)) => (StatusCode::OK, Json(view(goal, *done))),
        None => (StatusCode::NOT_FOUND, Json(json!({}))),
    }
}
async fn cancel(Path(id): Path<String>, State(runs): State<Runs>) -> Json<Value> {
    let mut map = runs.lock().unwrap();
    let (goal, done) = map.get_mut(&id).unwrap();
    assert_ne!(goal, "external");
    *done = true;
    let mut v = view(goal, true);
    v["run"]["status"] = json!("Cancelled");
    Json(v)
}
async fn step(Path(id): Path<String>, State(runs): State<Runs>) -> Json<Value> {
    let mut map = runs.lock().unwrap();
    let (goal, done) = map.get_mut(&id).unwrap();
    *done = true;
    Json(view(goal, true))
}
fn view(goal: &str, done: bool) -> Value {
    let status = if done {
        json!({"Completed":"verified"})
    } else {
        json!("Ready")
    };
    let usage = if done {
        json!([{"model":"test","prompt_tokens":2,"completion_tokens":3}])
    } else {
        json!([])
    };
    json!({"version":if done{1}else{0},"run":{"messages":[{},{"content":goal}],"status":status,"route":null,"usage":usage,"pending":[]}})
}

async fn in_schema(url: &str, schema: &'static str) -> (sqlx::PgPool, sqlx::PgPool) {
    let base = PgPoolOptions::new()
        .max_connections(2)
        .connect(url)
        .await
        .unwrap();
    for sql in [
        format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
        format!("CREATE SCHEMA {schema}"),
    ] {
        sqlx::query(&sql).execute(&base).await.unwrap();
    }
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            Box::pin(async move {
                let sql = format!("SET search_path TO {schema}");
                sqlx::query(&sql).execute(conn).await?;
                Ok(())
            })
        })
        .connect(url)
        .await
        .unwrap();
    (base, pool)
}

/// The statuses of runs by the first line of their goal, and the goals of the runs by id. `null`
/// means that the run has expired. The step of a run that is `Ready` answers it. Only the step of a
/// quick run does so at once. Any other step first announces itself and waits for its release.
#[derive(Clone, Default)]
struct Remote(Arc<Mutex<[HashMap<String, Value>; 2]>>, Arc<[Notify; 2]>);
impl Remote {
    fn set(&self, goal: &str, status: Value) {
        self.0.lock().unwrap()[0].insert(goal.into(), status);
    }
    fn status(&self, goal: &str) -> Value {
        self.0.lock().unwrap()[0][goal].clone()
    }
    fn answer(&self, goal: &str, missing: StatusCode) -> Result<Json<Value>, StatusCode> {
        // The summary quotes the answers of its children.
        match self.0.lock().unwrap()[0].get(goal.split('\n').next().unwrap()) {
            None => Err(StatusCode::SERVICE_UNAVAILABLE),
            Some(Value::Null) => Err(missing),
            Some(status) => {
                let run = json!({"messages":[{},{"content":goal}],"status":status,"usage":[],"pending":[]});
                Ok(Json(json!({"version":1,"run":run})))
            }
        }
    }
    async fn serve(&self) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let create = |Path(id): Path<String>,
                      State(all): State<Remote>,
                      Json(body): Json<Value>| async move {
            all.0.lock().unwrap()[1].insert(id, body["goal"].clone());
            all.answer(body["goal"].as_str().unwrap(), StatusCode::GONE)
        };
        let read = |Path(id): Path<String>, State(all): State<Remote>| async move {
            let goal = all.0.lock().unwrap()[1].get(&id).cloned();
            let goal = goal.ok_or(StatusCode::NOT_FOUND)?;
            all.answer(goal.as_str().unwrap(), StatusCode::NOT_FOUND)
        };
        let cancel = |Path(id): Path<String>, State(all): State<Remote>| async move {
            let goal = all.0.lock().unwrap()[1][&id].clone();
            let goal = goal.as_str().unwrap();
            all.set(goal.split('\n').next().unwrap(), json!("Cancelled"));
            all.answer(goal, StatusCode::NOT_FOUND)
        };
        let step = |Path(id): Path<String>, State(all): State<Remote>| async move {
            let goal = all.0.lock().unwrap()[1][&id].clone();
            let goal = goal.as_str().unwrap();
            let name = goal.split('\n').next().unwrap();
            if !name.ends_with("quick") {
                all.1[0].notify_one();
                all.1[1].notified().await;
            }
            all.set(name, json!({"Completed":"answer"}));
            all.answer(goal, StatusCode::NOT_FOUND)
        };
        let router = Router::new()
            .route("/runs/{id}", post(create).get(read))
            .route("/runs/{id}/step", post(step))
            .route("/runs/{id}/cancel", post(cancel))
            .with_state(self.clone());
        tokio::spawn(axum::serve(listener, router).into_future());
        endpoint
    }
}

struct Group {
    remote: Remote,
    endpoint: String,
    worker: Worker,
    pool: sqlx::PgPool,
}
impl Group {
    async fn new(pool: &sqlx::PgPool) -> Self {
        let remote = Remote::default();
        let endpoint = remote.serve().await;
        let budget = Budget::new(pool.clone(), 1000, 50).unwrap();
        budget.initialize().await.unwrap();
        let signer = Signer::new("test", "local", "k1", &"A".repeat(43), &"A".repeat(43)).unwrap();
        let http = harness_client::http().unwrap();
        let client = Client::new(http, signer, &endpoint, "a", "default").unwrap();
        let worker = Worker::new(pool.clone(), budget, client);
        worker.jobs().initialize().await.unwrap();
        Self {
            remote,
            endpoint,
            worker,
            pool: pool.clone(),
        }
    }
    async fn submit(&self, name: &str) {
        let terms = Terms {
            owner: vec![
                Some("test_a".into()),
                Some(self.endpoint.clone()),
                None,
                Some("default".into()),
            ],
            goals: vec![format!("{name} quick"), format!("{name} slow")],
            objective: format!("{name} summary"),
            timeout: 604800,
            idle: 604800,
        };
        self.worker.jobs().submit(name, &terms).await.unwrap();
    }
    async fn state(&self, name: &str) -> String {
        sqlx::query_scalar("SELECT state FROM jobs WHERE id=$1")
            .bind(name)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    /// Lets seconds pass without progress.
    async fn idle(&self, name: &str, seconds: i32) {
        sqlx::query("UPDATE jobs SET progress=progress-$1 WHERE id=$2")
            .bind(seconds)
            .bind(name)
            .execute(&self.pool)
            .await
            .unwrap();
    }
    /// How many answers the job has saved.
    async fn saved(&self, name: &str) -> usize {
        sqlx::query_scalar::<_, Option<String>>("SELECT statuses FROM jobs WHERE id=$1")
            .bind(name)
            .fetch_one(&self.pool)
            .await
            .unwrap()
            .map_or(0, |statuses| statuses.matches("Completed").count())
    }
}

#[tokio::test]
async fn a_group_outlives_its_finished_runs() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let (base, pool) = in_schema(&url, "outlive_test").await;
    let group = Group::new(&pool).await;
    let (remote, worker) = (&group.remote, &group.worker);
    let done = json!({"Completed":"answer"});

    // The second run waits for a person, or cannot be reached, for longer than the first one lives.
    for (name, slow) in [("asked", Some(json!("Approval"))), ("failing", None)] {
        group.submit(name).await;
        let (quick, second) = (format!("{name} quick"), format!("{name} slow"));
        remote.set(&quick, done.clone());
        if let Some(status) = slow {
            remote.set(&second, status);
        }
        assert_eq!(worker.tick_job(name).await.is_ok(), name == "asked");
        remote.set(&quick, Value::Null);
        remote.set(&second, done.clone());
        // The summary fails at first, so that both answers must be saved by then.
        assert!(worker.tick_job(name).await.is_err());
        remote.set(&second, Value::Null);
        remote.set(&format!("{name} summary"), done.clone());
        assert!(worker.tick_job(name).await.unwrap(), "{name}");
        assert_eq!(group.state(name).await, "completed");
    }

    // A run that is gone before its answer was saved ends the job, and the other run with it.
    group.submit("lost").await;
    remote.set("lost quick", json!("Approval"));
    remote.set("lost slow", json!("Approval"));
    worker.tick_job("lost").await.unwrap();
    remote.set("lost quick", Value::Null);
    worker.tick_job("lost").await.unwrap();
    assert_eq!(group.state("lost").await, "failed");
    worker.acknowledge("lost").await.unwrap();
    assert_eq!(remote.status("lost slow"), "Cancelled");

    // It does so even when the other run cannot be reached.
    group.submit("apart").await;
    remote.set("apart quick", Value::Null);
    assert!(worker.tick_job("apart").await.is_err());
    assert_eq!(group.state("apart").await, "failed");

    // A cancelled job also stops the summary of runs that are gone.
    group.submit("stopped").await;
    remote.set("stopped quick", done.clone());
    remote.set("stopped slow", done);
    remote.set("stopped summary", json!("Approval"));
    worker.tick_job("stopped").await.unwrap();
    remote.set("stopped quick", Value::Null);
    remote.set("stopped slow", Value::Null);
    worker.jobs().control("stopped", "cancel").await.unwrap();
    worker.acknowledge("stopped").await.unwrap();
    assert_eq!(remote.status("stopped summary"), "Cancelled");
    pool.close().await;
    sqlx::query("DROP SCHEMA outlive_test CASCADE")
        .execute(&base)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_finished_answer_is_saved_when_its_job_stops() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let (base, pool) = in_schema(&url, "answer_test").await;
    let group = Group::new(&pool).await;
    let (remote, worker) = (&group.remote, &group.worker);
    let [started, release] = &*remote.1;
    let done = json!({"Completed":"answer"});
    // The job stops during the step of its slow run, or of its summary when the others are done.
    let stop = async |name: &str, children: &Value, actions: &[&str]| {
        group.submit(name).await;
        remote.set(&format!("{name} quick"), children.clone());
        remote.set(&format!("{name} slow"), children.clone());
        remote.set(&format!("{name} summary"), json!("Ready"));
        let (tick, ()) = tokio::join!(worker.tick_job(name), async {
            started.notified().await;
            while remote.status(&format!("{name} quick")) == "Ready" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            for action in actions {
                match *action {
                    "wait" => group.idle(name, 604800).await,
                    _ => worker.jobs().control(name, action).await.unwrap(),
                }
            }
            release.notify_one();
        });
        assert!(tick.is_err());
    };
    let expire = |name: &str| {
        remote.set(&format!("{name} quick"), Value::Null);
        remote.set(&format!("{name} slow"), Value::Null);
    };

    stop("paused", &json!("Ready"), &["pause"]).await;
    assert_eq!(group.state("paused").await, "paused");
    assert_eq!(group.saved("paused").await, 2);
    expire("paused");
    remote.set("paused summary", done.clone());
    worker.jobs().control("paused", "resume").await.unwrap();
    worker.tick_job("paused").await.unwrap();
    assert_eq!(group.state("paused").await, "completed");

    stop("summarized", &done, &["pause"]).await;
    assert_eq!(group.state("summarized").await, "paused");
    assert_eq!(group.saved("summarized").await, 3);
    expire("summarized");
    remote.set("summarized summary", Value::Null);
    worker.jobs().control("summarized", "resume").await.unwrap();
    worker.tick_job("summarized").await.unwrap();
    assert_eq!(group.state("summarized").await, "completed");

    stop("cancelled", &json!("Ready"), &["cancel"]).await;
    assert_eq!(group.state("cancelled").await, "cancelled");
    assert_eq!(group.saved("cancelled").await, 2);

    // An answer that comes after the idle limit is saved, and the job still ends.
    stop("late", &done, &["wait"]).await;
    assert_eq!(group.state("late").await, "expired");
    assert_eq!(group.saved("late").await, 3);

    // An answer that the worker only has to fetch counts as progress too.
    group.submit("fetched").await;
    for run in ["quick", "slow"] {
        remote.set(&format!("fetched {run}"), json!("Approval"));
    }
    worker.tick_job("fetched").await.unwrap();
    remote.set("fetched quick", done.clone());
    for _ in 0..2 {
        group.idle("fetched", 600000).await;
        worker.tick_job("fetched").await.unwrap();
        remote.set("fetched slow", done.clone());
        remote.set("fetched summary", json!("Approval"));
    }
    assert_eq!(group.state("fetched").await, "waiting");

    // The worker dies while the slow run is at work. Its lock goes with its connection.
    group.submit("killed").await;
    remote.set("killed quick", json!("Ready"));
    remote.set("killed slow", json!("Ready"));
    let first_answer = async {
        started.notified().await;
        while group.saved("killed").await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        tick = worker.tick_job("killed") => panic!("the slow run ended: {tick:?}"),
        saved = tokio::time::timeout(Duration::from_secs(30), first_answer) => saved.unwrap(),
    }
    remote.set("killed quick", Value::Null);
    remote.set("killed slow", done.clone());
    remote.set("killed summary", done);
    let replaced = async {
        while !worker.tick_job("killed").await.unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), replaced)
        .await
        .unwrap();
    assert_eq!(group.state("killed").await, "completed");
    pool.close().await;
    sqlx::query("DROP SCHEMA answer_test CASCADE")
        .execute(&base)
        .await
        .unwrap();
}

#[tokio::test]
async fn grouped_work_survives_worker_replacement() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let (base, pool) = in_schema(&url, "worker_test").await;
    let runs: Runs = Default::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/runs/{id}", post(create).get(read))
                .route("/runs/{id}/step", post(step))
                .route("/runs/{id}/cancel", post(cancel))
                .with_state(runs.clone()),
        )
        .into_future(),
    );
    let budget = Budget::new(pool.clone(), 1000, 50)
        .unwrap()
        .with_rates(
            serde_json::from_value(json!({"test":{"input":1_000_000,"output":2_000_000}})).unwrap(),
        )
        .unwrap();
    budget.initialize().await.unwrap();
    let endpoint = format!("http://{address}");
    let make = || {
        Worker::new(
            pool.clone(),
            budget.clone(),
            Client::new(
                harness_client::http().unwrap(),
                Signer::new("test", "local", "k1", &"A".repeat(43), &"A".repeat(43)).unwrap(),
                &endpoint,
                "a",
                "default",
            )
            .unwrap(),
        )
    };
    let first = make();
    first.jobs().initialize().await.unwrap();
    let terms = Terms {
        owner: vec![
            Some("test_a".into()),
            Some(endpoint.clone()),
            None,
            Some("default".into()),
        ],
        goals: vec!["first".into(), "second".into()],
        objective: "combine".into(),
        timeout: 120,
        idle: 60,
    };
    first.jobs().submit("job", &terms).await.unwrap();
    assert_eq!(first.due().await.unwrap(), vec!["job"]);
    let second = make();
    let (left, right) = tokio::join!(first.tick_job("job"), second.tick_job("job"));
    assert!(left.is_ok() && right.is_ok());
    assert_eq!(runs.lock().unwrap().len(), 3);
    let charges: (i64, i64) = sqlx::query_as("SELECT count(*),sum(actual)::bigint FROM charges")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(charges, (3, 24));
    let row = sqlx::query("SELECT state,statuses FROM jobs WHERE id='job'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("state"), "completed");
    assert!(row.get::<String, _>("statuses").contains("verified"));
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM history),(SELECT count(*) FROM messages),(SELECT count(*) FROM run_groups)").fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (6, 9, 1));
    second.acknowledge("job").await.unwrap();
    assert!(first.due().await.unwrap().is_empty());
    for key in ["stopped", "unstarted"] {
        first.jobs().submit(key, &terms).await.unwrap();
        let claim = first.jobs().claim(key).await.unwrap().unwrap();
        let group = claim.group.clone();
        first.jobs().release(claim).await.unwrap();
        if key == "stopped" {
            let stored = intelligence_core::journal::encode(&json!([
                endpoint,
                null,
                terms.goals,
                terms.objective
            ]))
            .unwrap();
            sqlx::query("INSERT INTO run_groups VALUES($1,$2,1)")
                .bind(&group)
                .bind(stored)
                .execute(&pool)
                .await
                .unwrap();
            assert!(second.tick_job(key).await.is_err());
        } else {
            first.jobs().control(key, "cancel").await.unwrap();
            second.acknowledge(key).await.unwrap();
        }
        assert_eq!(runs.lock().unwrap().len(), 3);
    }
    // A registered group predates this worker. The first child already
    // finished, the second awaits a step and the summary has not started.
    let key = "takeover";
    let old = intelligence_core::journal::encode(&terms).unwrap();
    sqlx::query("INSERT INTO jobs(id,terms,state,generation,deadline,progress) VALUES($1,$2,'waiting',9,extract(epoch from now())+120,extract(epoch from now()))").bind(key).bind(old).execute(&pool).await.unwrap();
    use sha2::{Digest, Sha256};
    let identity = format!(r#"[["test_a", "{endpoint}", null, "default"], "takeover"]"#);
    let group = format!("job_{:x}", Sha256::digest(identity.as_bytes()))[..52].to_string();
    let stored = format!(r#"["{endpoint}", null, ["first", "second"], "combine"]"#);
    sqlx::query("INSERT INTO run_groups VALUES($1,$2,0)")
        .bind(&group)
        .bind(stored)
        .execute(&pool)
        .await
        .unwrap();
    {
        let mut remote = runs.lock().unwrap();
        remote.insert(format!("{group}_0"), ("first".into(), true));
        remote.insert(format!("{group}_1"), ("second".into(), false));
    }
    assert!(second.tick_job(key).await.unwrap());
    let row: (String, i64) =
        sqlx::query_as("SELECT state,generation FROM jobs WHERE id='takeover'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, ("completed".into(), 10));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM charges WHERE run=$1")
            .bind(format!("{group}_0"))
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    assert!(runs.lock().unwrap()[&group].1);
    let mut mixed = terms.clone();
    mixed.goals = vec!["external".into(), "queued".into()];
    first.jobs().submit("mixed", &mixed).await.unwrap();
    let mut claim = first.jobs().claim("mixed").await.unwrap().unwrap();
    first
        .jobs()
        .checkpoint("mixed", &mut claim, None, false)
        .await
        .unwrap();
    let external = format!("{}_0", claim.group);
    let queued = format!("{}_1", claim.group);
    first.jobs().release(claim).await.unwrap();
    {
        let mut remote = runs.lock().unwrap();
        remote.insert(external.clone(), ("external".into(), false));
        remote.insert(queued.clone(), ("queued".into(), false));
    }
    first.jobs().control("mixed", "cancel").await.unwrap();
    assert!(second.acknowledge("mixed").await.is_err());
    assert!(!runs.lock().unwrap()[&external].1);
    assert!(runs.lock().unwrap()[&queued].1);
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT acknowledged FROM jobs WHERE id='mixed'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    mixed.goals = vec!["upstream failure".into()];
    first.jobs().submit("retry", &mixed).await.unwrap();
    assert!(second.tick_job("retry").await.is_err());
    let retry: (String, i32, bool) = sqlx::query_as(
        "SELECT error,failures,due>extract(epoch from now()) FROM job_poll WHERE id='retry'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(retry, ("HTTPError".into(), 1, true));
    server.abort();
    pool.close().await;
    sqlx::query("DROP SCHEMA worker_test CASCADE")
        .execute(&base)
        .await
        .unwrap();
}
