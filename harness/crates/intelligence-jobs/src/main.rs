use futures_util::{StreamExt, stream};
use harness_client::{Client, Signer};
use intelligence_jobs::{Budget, conversations::Conversations, worker::Worker};
use sqlx::postgres::PgPoolOptions;
use std::{env, error::Error, time::Duration};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let url = env::var("JOB_DATABASE_URL")?;
    let signer = Signer::new(
        &env::var("JOB_APP")?,
        &env::var("JOB_ENVIRONMENT")?,
        &env::var("JOB_KEY_ID")?,
        &env::var("JOB_KEY")?,
        &env::var("JOB_SEAL")?,
    )
    .ok_or("Invalid JOB_APP, JOB_ENVIRONMENT, JOB_KEY_ID, JOB_KEY or JOB_SEAL")?;
    let route = env::var("JOB_ROUTE").unwrap_or_else(|_| "default".into());
    let client = Client::new(
        harness_client::http()?,
        signer,
        &env::var("JOB_ENDPOINT")?,
        &env::var("JOB_SPACE")?,
        &route,
    )?;
    let daily = env::var("JOB_DAILY_MICROS")?.parse::<i64>()?;
    let ceiling = env::var("JOB_CALL_MICROS")?.parse::<i64>()?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await?;
    intelligence_database::prepare_job_schema(&admin).await?;
    admin.close().await;
    let pool = PgPoolOptions::new()
        .max_connections(12)
        .after_connect(|conn, _| {
            Box::pin(intelligence_database::job_store::configure_session(conn))
        })
        .connect(&url)
        .await?;
    let budget = Budget::new(pool.clone(), daily, ceiling).map_err(|_| "Invalid budget")?;
    let rates = serde_json::from_str(&env::var("JOB_MODEL_RATES").unwrap_or_else(|_| "{}".into()))
        .map_err(|error| format!("Invalid JOB_MODEL_RATES: {error}"))?;
    let budget = budget
        .with_rates(rates)
        .map_err(|_| "Invalid JOB_MODEL_RATES: a rate is too high")?;
    let (shutdown, mut stopped) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            if let Ok(mut terminate) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                tokio::select! { _=tokio::signal::ctrl_c()=>{}, _=terminate.recv()=>{} }
            } else {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
        let _ = shutdown.send(true);
    });
    let concurrency = env::var("JOB_CONCURRENCY")
        .unwrap_or_else(|_| "2".into())
        .parse::<usize>()?;
    if !(1..=4).contains(&concurrency) {
        return Err("JOB_CONCURRENCY must be 1 to 4".into());
    }
    if env::var("JOB_MODE").as_deref() == Ok("conversations") {
        let queue = Conversations::new(pool.clone(), budget, client);
        queue
            .initialize()
            .await
            .map_err(|_| "Conversation initialization failed")?;
        while !*stopped.borrow() {
            match queue.sessions().await {
                Ok(sessions) => {
                    stream::iter(sessions)
                        .for_each_concurrent(concurrency, |session| {
                            let queue = &queue;
                            async move {
                                if queue.advance(&session).await.is_err() {
                                    eprintln!("Conversation deferred");
                                }
                            }
                        })
                        .await;
                }
                Err(_) => eprintln!("Conversation scan deferred"),
            }
            tokio::select! {_=stopped.changed()=>{},_=tokio::time::sleep(Duration::from_secs(5))=>{}}
        }
    } else {
        let worker = Worker::new(pool.clone(), budget, client);
        worker
            .jobs()
            .initialize()
            .await
            .map_err(|_| "Worker initialization failed")?;
        while !*stopped.borrow() {
            match worker.due().await {
                Ok(jobs) => {
                    stream::iter(jobs)
                        .for_each_concurrent(concurrency, |job| {
                            let worker = &worker;
                            async move {
                                if worker.tick_job(&job).await.is_err() {
                                    eprintln!("Job deferred");
                                }
                            }
                        })
                        .await;
                }
                Err(_) => eprintln!("Job scan deferred"),
            }
            tokio::select! {_=stopped.changed()=>{},_=tokio::time::sleep(Duration::from_secs(5))=>{}}
        }
    }
    pool.close().await;
    Ok(())
}
