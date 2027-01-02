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
};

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

#[tokio::test]
async fn grouped_work_survives_worker_replacement() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let base = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("worker_test_{}", std::process::id());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&base)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .after_connect({
            let schema = schema.clone();
            move |conn, _| {
                let schema = schema.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path TO {schema}"))
                        .execute(conn)
                        .await?;
                    Ok(())
                })
            }
        })
        .connect(&url)
        .await
        .unwrap();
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
        .with_rates(std::collections::BTreeMap::from([(
            "test".into(),
            [1_000_000, 2_000_000],
        )]))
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
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&base)
        .await
        .unwrap();
}
