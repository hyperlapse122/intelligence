use intelligence_jobs::jobs::{Error, Jobs, Terms};
use sqlx::postgres::PgPoolOptions;

#[tokio::test]
async fn ownership_generation_and_timer_recovery() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let base = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("jobs_test_{}", std::process::id());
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
    let owner = vec![
        Some("a".into()),
        Some("http://localhost".into()),
        None,
        Some("default".into()),
    ];
    let jobs = Jobs::new(pool.clone(), owner.clone());
    let (left, right) = tokio::join!(jobs.initialize(), jobs.initialize());
    left.unwrap();
    right.unwrap();
    let mut wrong = owner.clone();
    wrong[0] = Some("other".into());
    assert!(Jobs::new(pool.clone(), wrong).initialize().await.is_err());
    assert!(intelligence_database::native(&pool).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM seaql_migrations")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    let terms = Terms {
        owner: owner.clone(),
        goals: vec!["first".into()],
        objective: "combine".into(),
        timeout: 60,
        idle: 30,
    };
    jobs.submit("sample", &terms).await.unwrap();
    jobs.submit("sample", &terms).await.unwrap();
    let mut changed = terms.clone();
    changed.goals[0] = "other".into();
    assert!(matches!(
        jobs.submit("sample", &changed).await,
        Err(Error::Changed)
    ));
    let mut first = jobs.claim("sample").await.unwrap().unwrap();
    assert_eq!(
        first.group,
        "job_66f8d9ac5bca8dcd862641224d6f37857e59ad74a273bb4d"
    );
    assert!(jobs.claim("sample").await.unwrap().is_none());
    jobs.control("sample", "pause").await.unwrap();
    assert!(matches!(
        jobs.checkpoint("sample", &mut first, None, false).await,
        Err(Error::Interrupted)
    ));
    jobs.control("sample", "resume").await.unwrap();
    assert!(matches!(
        jobs.checkpoint("sample", &mut first, None, true).await,
        Err(Error::Interrupted)
    ));
    let answer = serde_json::json!({"Completed":"answer"});
    let saved = async || {
        sqlx::query_scalar::<_, Option<String>>("SELECT statuses FROM jobs WHERE id='sample'")
            .fetch_one(&pool)
            .await
            .unwrap()
            .is_some_and(|statuses| statuses.contains("answer"))
    };
    assert!(matches!(
        jobs.save_answer("sample", &mut first, "run", &answer).await,
        Err(Error::Interrupted)
    ));
    assert!(!saved().await);
    assert!(jobs.claim("sample").await.unwrap().is_none());
    let first_generation = first.generation;
    jobs.release(first).await.unwrap();
    let mut second = jobs.claim("sample").await.unwrap().unwrap();
    assert_eq!(second.generation, first_generation + 3);
    jobs.checkpoint("sample", &mut second, None, true)
        .await
        .unwrap();
    assert_eq!(second.terms, terms);
    // A worker that lost its lock writes nothing, even before another one has claimed the job.
    let lost = sqlx::query("SELECT pg_terminate_backend(pg_backend_pid())")
        .execute(&mut *second.connection)
        .await;
    assert!(lost.is_err());
    assert!(
        jobs.save_answer("sample", &mut second, "run", &answer)
            .await
            .is_err()
    );
    drop(second);
    assert!(!saved().await);
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&base)
        .await
        .unwrap();
}

#[tokio::test]
async fn lock_holder() {
    let Ok(url) = std::env::var("JOB_TEST_LOCK_DATABASE") else {
        return;
    };
    let schema = std::env::var("JOB_TEST_LOCK_SCHEMA").unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .after_connect(move |conn, _| {
            let schema = schema.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path TO {schema}"))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    let owner = vec![
        Some("a".into()),
        Some("http://crash".into()),
        None,
        Some("default".into()),
    ];
    let jobs = Jobs::new(pool, owner);
    let _claim = jobs.claim("sample").await.unwrap().unwrap();
    println!("CLAIMED");
    use std::io::Write;
    std::io::stdout().flush().unwrap();
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn killed_process_releases_session_lock() {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let base = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("crash_test_{}", std::process::id());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&base)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(4)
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
    let owner = vec![
        Some("a".into()),
        Some("http://crash".into()),
        None,
        Some("default".into()),
    ];
    let jobs = Jobs::new(pool.clone(), owner.clone());
    jobs.initialize().await.unwrap();
    jobs.submit(
        "sample",
        &Terms {
            owner,
            goals: vec!["first".into()],
            objective: "combine".into(),
            timeout: 60,
            idle: 30,
        },
    )
    .await
    .unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "lock_holder", "--nocapture"])
        .env("JOB_TEST_LOCK_DATABASE", &url)
        .env("JOB_TEST_LOCK_SCHEMA", &schema)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let generation: i64 = sqlx::query_scalar("SELECT generation FROM jobs WHERE id='sample'")
            .fetch_one(&pool)
            .await
            .unwrap();
        if generation == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "child never acquired lock");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(jobs.claim("sample").await.unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
    let claim = jobs.claim("sample").await.unwrap().unwrap();
    assert_eq!(claim.generation, 2);
    jobs.release(claim).await.unwrap();
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&base)
        .await
        .unwrap();
}
