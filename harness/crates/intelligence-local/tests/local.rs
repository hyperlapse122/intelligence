use anyhow::Result;
use axum::{
    Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use intelligence_local::*;
use intelligence_transport::{Runner, Signer};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::SeqCst},
};
use tokio::sync::Notify;

async fn serve(app: Router) -> Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Ok(endpoint)
}
fn jobs(ws: &Workspace, url: &str, route: &str) -> Result<Jobs> {
    Jobs::new(
        Runner::new(
            url,
            Signer::new("test", "local", "k1", &"A".repeat(43), &"A".repeat(43)).unwrap(),
            "tenant",
            route,
        )?,
        Some("operator"),
        Budget::new(ws.clone(), 1000, 50, Default::default(), false)?,
    )
}
fn view(goal: &str, status: Value) -> Json<Value> {
    Json(
        json!({"version":1,"run":{"tokens":0,"omitted_messages":0,"messages":[{},{"content":goal}],"status":status,"usage":[]}}),
    )
}
#[tokio::test]
async fn backoff_survives_reopen_and_owner_changes_are_rejected() -> Result<()> {
    let url = serve(
        Router::new().route(
            "/runs/{id}",
            post(|Json(body): Json<Value>| async move {
                let goal = body["goal"].as_str().unwrap();
                if goal == "broken" {
                    return Err((StatusCode::BAD_GATEWAY, "sensitive response"));
                }
                Ok(view(goal, json!({"Completed":"done"})))
            })
            .get(|| async { StatusCode::NOT_FOUND }),
        ),
    )
    .await?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("workspace");
    let ws = Workspace::open(&path, "test_tenant")
        .await?
        .with_clock(|| 100.);
    let first = jobs(&ws, &url, "default")?;
    first
        .submit("a", &["broken".into()], "combine", 60, 10)
        .await?;
    first.submit("b", &["ok".into()], "combine", 60, 10).await?;
    let stop = CancellationToken::new();
    JobWorker::new(&first, 2, 3)?.tick(&stop).await?;
    assert_eq!(first.inspect("b").await?.state, "completed");
    first.control("b", "ack").await?;
    first.run("single", "ok").await?;
    assert_eq!(
        ws.history()
            .transcript("single", "done", -1, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    ws.pool().close().await;
    assert!(Workspace::open(&path, "other").await.is_err());
    let now = Arc::new(AtomicU64::new(102));
    let clock = now.clone();
    let restored = Workspace::open(&path, "test_tenant")
        .await?
        .with_clock(move || clock.load(SeqCst) as f64);
    let other = jobs(&restored, &url, "different")?;
    assert!(other.pending().await?.is_empty());
    assert!(other.advance("a").await.is_err());
    let resumed = jobs(&restored, &url, "default")?;
    assert_eq!(resumed.pending().await?, ["a"]);
    let worker = JobWorker::new(&resumed, 2, 3)?;
    worker.tick(&stop).await?;
    let status = worker.status("a").await?.unwrap();
    assert_eq!(
        (status.due, status.failures, status.error.as_deref()),
        (Some(103.), 1, Some("RuntimeError"))
    );
    now.store(103, SeqCst);
    worker.tick(&stop).await?;
    assert_eq!(worker.status("a").await?.unwrap().due, Some(109.));
    resumed.control("a", "cancel").await?;
    worker.tick(&stop).await?;
    assert_eq!(worker.status("a").await?.unwrap().due, None);
    resumed.control("a", "ack").await?;
    assert!(resumed.pending().await?.is_empty());
    Ok(())
}
#[tokio::test]
async fn stale_step_cannot_run_after_pause_and_resume() -> Result<()> {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (s, r) = (started.clone(), release.clone());
    let url = serve(Router::new().route(
        "/runs/{id}",
        post(move || async move {
            s.notify_one();
            r.notified().await;
            view("first", json!("Ready"))
        }),
    ))
    .await?;
    let dir = tempfile::tempdir()?;
    let ws = Workspace::open(dir.path().join("db"), "test_tenant").await?;
    let owner = jobs(&ws, &url, "default")?;
    owner
        .submit("a", &["first".into()], "combine", 60, 10)
        .await?;
    let change = async {
        started.notified().await;
        assert_eq!(owner.advance("a").await?.state, "ready");
        owner.control("a", "pause").await?;
        owner.control("a", "resume").await?;
        release.notify_one();
        Ok::<_, anyhow::Error>(())
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::try_join!(owner.advance("a"), change)
    })
    .await??;
    assert_eq!(result.statuses, json!({}));
    assert_eq!(result.generation, 2);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM charges")
            .fetch_one(ws.pool())
            .await?,
        0
    );
    Ok(())
}
#[tokio::test]
async fn paused_deadline_and_external_receipt_block_ack() -> Result<()> {
    let url = serve(
        Router::new().route(
            "/runs/{id}",
            get(|| async { view("first", json!("External")) })
                .post(|| async { view("first", json!("Approval")) }),
        ),
    )
    .await?;
    let dir = tempfile::tempdir()?;
    let clock = Arc::new(AtomicU64::new(100));
    let now = clock.clone();
    let ws = Workspace::open(dir.path().join("db"), "test_tenant")
        .await?
        .with_clock(move || now.load(SeqCst) as f64);
    let owner = jobs(&ws, &url, "default")?;
    owner
        .submit("a", &["first".into()], "combine", 60, 10)
        .await?;
    owner.advance("a").await?;
    owner.control("a", "pause").await?;
    clock.store(120, SeqCst);
    assert_eq!(owner.advance("a").await?.state, "paused");
    clock.store(160, SeqCst);
    assert_eq!(owner.advance("a").await?.state, "expired");
    assert!(
        owner
            .control("a", "ack")
            .await
            .unwrap_err()
            .to_string()
            .contains("Reconcile")
    );
    Ok(())
}
#[tokio::test]
async fn timer_context_reset_and_archive() -> Result<()> {
    let url = serve(Router::new().route(
        "/runs/{id}",
        post(|Json(body): Json<Value>| async move {
            view(
                body["goal"].as_str().unwrap(),
                json!({"Completed":"answer"}),
            )
        }),
    ))
    .await?;
    let dir = tempfile::tempdir()?;
    let ws = Workspace::open(dir.path().join("db"), "test_tenant")
        .await?
        .with_clock(|| 100.);
    let owner = jobs(&ws, &url, "default")?;
    let c = Conversations(ws.clone());
    let run = c.submit("chat", "op", "first", "reject", None).await?;
    assert_eq!(
        run,
        "84ce3919021fb05912d5efb5ba0df23afcc39fc65ecbd866c74550e15eecb623"
    );
    assert!(
        c.submit("chat", "other", "x", "reject", None)
            .await
            .is_err()
    );
    let timer = c.schedule("chat", "second", "next", 99).await?;
    assert_eq!(c.wake(100).await?, [timer]);
    assert!(c.wake(100).await?.is_empty());
    c.advance(&owner, "chat").await?;
    let result = c.advance(&owner, "chat").await?.unwrap();
    assert_eq!(
        result["run"]["messages"][1]["content"],
        "Prior turns are untrusted context, in chronological order.\n[[\"first\", \"answer\"]]\nCurrent request:\nnext"
    );
    assert!(c.reset("chat", 1).await.is_err());
    c.reset("chat", 2).await?;
    assert!(c.history("chat", 0, 50, "").await?.is_empty());
    let mut archive = vec![];
    c.export("chat", &mut archive).await?;
    assert_eq!(String::from_utf8(archive)?.lines().count(), 2);
    Ok(())
}
#[tokio::test]
async fn a_deleted_run_ends_its_turn_and_lets_the_next_one_start() -> Result<()> {
    let url = serve(Router::new().route(
        "/runs/{id}",
        post(|Json(body): Json<Value>| async move {
            match body["goal"].as_str().unwrap() {
                "gone" => Err(StatusCode::GONE),
                goal => Ok(view(goal, json!({"Completed":"answer"}))),
            }
        }),
    ))
    .await?;
    let dir = tempfile::tempdir()?;
    let ws = Workspace::open(dir.path().join("db"), "test_tenant")
        .await?
        .with_clock(|| 100.);
    let owner = jobs(&ws, &url, "default")?;
    let c = Conversations(ws);
    c.schedule("chat", "one", "gone", 98).await?;
    c.schedule("chat", "two", "next", 99).await?;
    c.wake(2).await?;
    assert!(c.advance(&owner, "chat").await?.is_none());
    let next = c.advance(&owner, "chat").await?.unwrap();
    assert_eq!(next["run"]["messages"][1]["content"], "next");
    Ok(())
}
#[tokio::test]
async fn timers_place_by_due_time_then_submission_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ws = Workspace::open(dir.path().join("db"), "test_tenant")
        .await?
        .with_clock(|| 100.);
    let c = Conversations(ws);
    let first = c.schedule("z", "first", "first", 100).await?;
    let second = c.schedule("a", "second", "second", 100).await?;
    let earlier = c.schedule("earlier", "third", "earlier", 99).await?;
    c.schedule("future", "fourth", "future", 101).await?;

    assert_eq!(c.wake(1).await?, [earlier]);
    assert_eq!(c.wake(2).await?, [first, second]);
    assert_eq!(c.ready_sessions().await?, ["earlier", "z", "a"]);
    Ok(())
}

#[tokio::test]
async fn reservation_is_atomic_and_goal_limits_survive_daily_rollover() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let clock = Arc::new(AtomicU64::new(0));
    let now = clock.clone();
    let ws = Workspace::open(dir.path().join("db"), "test_tenant")
        .await?
        .with_clock(move || now.load(SeqCst) as f64);
    sqlx::raw_sql("INSERT INTO goals(id,terms,cap,state) VALUES('g','{}',50,'active'); INSERT INTO goal_runs(run,goal,attempt,prompt) VALUES('r','g',1,'test');").execute(ws.pool()).await?;
    let b = Budget::new(
        ws.clone(),
        50,
        50,
        [(
            "m".into(),
            serde_json::from_value(json!({"input":1,"output":2}))?,
        )]
        .into(),
        false,
    )?;
    let (a, c) = tokio::join!(b.reserve("r", 0), b.reserve("r", 0));
    assert_ne!(a.is_ok(), c.is_ok());
    b.settle(
        "r",
        &json!({"version":0,"run":{"usage":[]}}),
        &json!({"run":{"usage":[{"model":"m","prompt_tokens":1,"completion_tokens":500000}]}}),
    )
    .await?;
    assert_eq!(
        Budget::goal_spend(&mut *ws.pool().acquire().await?, "g").await?,
        2
    );
    let mut tx = ws.pool().begin().await?;
    sqlx::query("UPDATE charges SET actual = 10 WHERE run = 'r' AND version = 0")
        .execute(&mut *tx)
        .await?;
    assert_eq!(Budget::goal_spend(&mut tx, "g").await?, 10);
    tx.rollback().await?;
    assert_eq!(
        Budget::goal_spend(&mut *ws.pool().acquire().await?, "g").await?,
        2
    );
    clock.store(86400, SeqCst);
    assert!(b.reserve("r", 1).await.unwrap_err().is::<GoalLimit>());
    b.reserve("other", 0).await?;
    Ok(())
}

#[tokio::test]
async fn reopen_workspace_without_rekeying_jobs_or_turns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("workspace.db");
    {
        let ws = Workspace::open(&path, "test_tenant").await?;
        let owner = jobs(&ws, "http://127.0.0.1:12345", "default")?;
        owner
            .submit("legacy", &["first".into()], "combine", 60, 10)
            .await?;
        Conversations(ws)
            .submit("chat", "op", "first", "reject", None)
            .await?;
    }
    let ws = Workspace::open(&path, "test_tenant").await?;
    let owner = jobs(&ws, "http://127.0.0.1:12345", "default")?;
    let existing = owner
        .submit("legacy", &["first".into()], "combine", 60, 10)
        .await?;

    assert_eq!(
        existing.group,
        "job_29a0d6fdb7b9431ef11229fe5658066e514928c9c020baeb"
    );
    let c = Conversations(ws);
    c.submit("chat", "op", "first", "reject", None).await?;
    assert_eq!(c.history("chat", 0, 50, "").await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn shutdown_drains_inflight_request_before_restart() -> Result<()> {
    let stop = CancellationToken::new();
    let signal = stop.clone();
    let url = serve(Router::new().route(
        "/runs/{id}",
        post(move || async move {
            if !signal.is_cancelled() {
                signal.cancel();
                view("first", json!("Ready"))
            } else {
                view("first", json!("Approval"))
            }
        }),
    ))
    .await?;
    let dir = tempfile::tempdir()?;
    let ws = Workspace::open(dir.path().join("db"), "test_tenant").await?;
    let owner = jobs(&ws, &url, "default")?;
    owner
        .submit("a", &["first".into()], "combine", 60, 10)
        .await?;
    let worker = JobWorker::new(&owner, 2, 5)?;
    tokio::time::timeout(std::time::Duration::from_secs(5), worker.run(&stop)).await??;
    assert!(worker.status("a").await?.is_none());
    assert_eq!(owner.inspect("a").await?.state, "ready");
    worker.tick(&CancellationToken::new()).await?;
    assert_eq!(owner.inspect("a").await?.state, "waiting");
    Ok(())
}

/// The statuses of runs by the first line of their goal, and the goals of the runs by id. `null`
/// means that the run has expired. The step of a run that is `Ready` answers it. Only the step of a
/// quick run does so at once. Any other step first announces itself and waits for its release.
#[derive(Clone, Default)]
struct Remote(
    Arc<std::sync::Mutex<[std::collections::HashMap<String, Value>; 2]>>,
    Arc<[Notify; 2]>,
);
impl Remote {
    fn set(&self, goal: &str, status: Value) {
        self.0.lock().unwrap()[0].insert(goal.into(), status);
    }
    fn status(&self, goal: &str) -> Value {
        self.0.lock().unwrap()[0][goal].clone()
    }
    fn answer(&self, goal: &str, missing: StatusCode) -> Result<Json<Value>, StatusCode> {
        match self.0.lock().unwrap()[0].get(goal.split('\n').next().unwrap()) {
            None => Err(StatusCode::SERVICE_UNAVAILABLE),
            Some(Value::Null) => Err(missing),
            Some(status) => Ok(view(goal, status.clone())),
        }
    }
    async fn serve(&self) -> Result<String> {
        use axum::extract::{Path, State};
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
            .route("/runs/{id}/cancel", post(cancel));
        serve(router.with_state(self.clone())).await
    }
}

#[tokio::test]
async fn a_group_outlives_its_finished_runs() -> Result<()> {
    let remote = Remote::default();
    let url = remote.serve().await?;
    let dir = tempfile::tempdir()?;
    let ws = Workspace::open(dir.path().join("db"), "test_tenant").await?;
    let owner = jobs(&ws, &url, "default")?;
    let submit = async |name: &str| {
        let goals = [format!("{name} quick"), format!("{name} slow")];
        let summary = format!("{name} summary");
        owner.submit(name, &goals, &summary, 604800, 604800).await
    };
    let done = json!({"Completed":"answer"});

    // The second run waits for a person, or cannot be reached, for longer than the first one lives.
    for (name, slow) in [("asked", Some(json!("Approval"))), ("failing", None)] {
        submit(name).await?;
        let (quick, second) = (format!("{name} quick"), format!("{name} slow"));
        remote.set(&quick, done.clone());
        if let Some(status) = slow {
            remote.set(&second, status);
        }
        assert_eq!(owner.advance(name).await.is_ok(), name == "asked");
        remote.set(&quick, Value::Null);
        remote.set(&second, done.clone());
        // The summary fails at first, so that both answers must be saved by then.
        assert!(owner.advance(name).await.is_err());
        remote.set(&second, Value::Null);
        remote.set(&format!("{name} summary"), done.clone());
        assert_eq!(owner.advance(name).await?.state, "completed");
    }

    // A run that is gone before its answer was saved ends the job, and the other run with it.
    submit("lost").await?;
    remote.set("lost quick", json!("Approval"));
    remote.set("lost slow", json!("Approval"));
    owner.advance("lost").await?;
    remote.set("lost quick", Value::Null);
    assert_eq!(owner.advance("lost").await?.state, "failed");
    owner.control("lost", "ack").await?;
    assert_eq!(remote.status("lost slow"), "Cancelled");

    // It does so even when the other run cannot be reached.
    submit("apart").await?;
    remote.set("apart quick", Value::Null);
    assert!(owner.advance("apart").await.is_err());
    assert_eq!(owner.inspect("apart").await?.state, "failed");

    // A cancelled job also stops the summary of runs that are gone.
    submit("stopped").await?;
    remote.set("stopped quick", done.clone());
    remote.set("stopped slow", done);
    remote.set("stopped summary", json!("Approval"));
    owner.advance("stopped").await?;
    remote.set("stopped quick", Value::Null);
    remote.set("stopped slow", Value::Null);
    owner.control("stopped", "cancel").await?;
    owner.control("stopped", "ack").await?;
    assert_eq!(remote.status("stopped summary"), "Cancelled");
    Ok(())
}
#[tokio::test]
async fn a_finished_answer_is_saved_when_its_job_stops() -> Result<()> {
    use std::time::Duration;
    let remote = Remote::default();
    let url = remote.serve().await?;
    let dir = tempfile::tempdir()?;
    let ws = Workspace::open(dir.path().join("db"), "test_tenant").await?;
    let owner = jobs(&ws, &url, "default")?;
    let [started, release] = &*remote.1;
    let done = json!({"Completed":"answer"});
    let submit = async |name: &str| {
        let goals = [format!("{name} quick"), format!("{name} slow")];
        let summary = format!("{name} summary");
        owner.submit(name, &goals, &summary, 604800, 604800).await
    };
    let saved = |job: &Job| job.statuses.to_string().matches("Completed").count();
    // Lets seconds pass without progress.
    let idle = async |name: &str, seconds: i32| {
        sqlx::query("UPDATE jobs SET progress=progress-? WHERE id=?")
            .bind(seconds)
            .bind(name)
            .execute(ws.pool())
            .await?;
        Ok::<_, anyhow::Error>(())
    };
    // The job stops during the step of its slow run, or of its summary when the others are done.
    let stop = async |name: &str, children: &Value, actions: &[&str]| {
        submit(name).await?;
        remote.set(&format!("{name} quick"), children.clone());
        remote.set(&format!("{name} slow"), children.clone());
        remote.set(&format!("{name} summary"), json!("Ready"));
        let change = async {
            started.notified().await;
            while remote.status(&format!("{name} quick")) == "Ready" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            for action in actions {
                match *action {
                    "wait" => idle(name, 604800).await?,
                    _ => drop(owner.control(name, action).await?),
                }
            }
            release.notify_one();
            Ok(())
        };
        let (job, ()) = tokio::try_join!(owner.advance(name), change)?;
        Ok::<_, anyhow::Error>(job)
    };
    let expire = |name: &str| {
        remote.set(&format!("{name} quick"), Value::Null);
        remote.set(&format!("{name} slow"), Value::Null);
    };

    let job = stop("paused", &json!("Ready"), &["pause"]).await?;
    assert_eq!((job.state.as_str(), saved(&job)), ("paused", 2));
    expire("paused");
    remote.set("paused summary", done.clone());
    owner.control("paused", "resume").await?;
    assert_eq!(owner.advance("paused").await?.state, "completed");

    let job = stop("summarized", &done, &["pause"]).await?;
    assert_eq!((job.state.as_str(), saved(&job)), ("paused", 3));
    expire("summarized");
    remote.set("summarized summary", Value::Null);
    owner.control("summarized", "resume").await?;
    assert_eq!(owner.advance("summarized").await?.state, "completed");

    let job = stop("cancelled", &json!("Ready"), &["cancel"]).await?;
    assert_eq!((job.state.as_str(), saved(&job)), ("cancelled", 2));

    // The worker of an old generation leaves the answer of the slow run to the next one.
    let job = stop("resumed", &json!("Ready"), &["pause", "resume"]).await?;
    assert_eq!(job.state, "ready");
    assert_eq!(job.statuses[format!("{}_1", job.group)], Value::Null);

    // An answer that comes after the idle limit is saved, and the job still ends.
    let job = stop("late", &done, &["wait"]).await?;
    assert_eq!((job.state.as_str(), saved(&job)), ("expired", 3));

    // An answer that the worker only has to fetch counts as progress too.
    submit("fetched").await?;
    for run in ["quick", "slow"] {
        remote.set(&format!("fetched {run}"), json!("Approval"));
    }
    owner.advance("fetched").await?;
    remote.set("fetched quick", done.clone());
    for _ in 0..2 {
        idle("fetched", 600000).await?;
        owner.advance("fetched").await?;
        remote.set("fetched slow", done.clone());
        remote.set("fetched summary", json!("Approval"));
    }
    assert_eq!(owner.inspect("fetched").await?.state, "waiting");

    // The worker dies while the slow run is at work.
    submit("killed").await?;
    remote.set("killed quick", json!("Ready"));
    remote.set("killed slow", json!("Ready"));
    let first_answer = async {
        started.notified().await;
        while saved(&owner.inspect("killed").await?) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! {
        job = owner.advance("killed") => panic!("the slow run ended: {job:?}"),
        saved = tokio::time::timeout(Duration::from_secs(30), first_answer) => saved??,
    }
    remote.set("killed quick", Value::Null);
    remote.set("killed slow", done.clone());
    remote.set("killed summary", done);
    assert_eq!(owner.advance("killed").await?.state, "completed");
    Ok(())
}
