use super::*;
use futures::{
    StreamExt,
    stream::{self, FuturesUnordered},
};
use intelligence_database::{local_store::jobs as store, orm::DbErr};
use std::collections::{HashMap, HashSet};
pub use tokio_util::sync::CancellationToken;

#[derive(sqlx::FromRow, Debug)]
pub struct PollStatus {
    pub due: Option<f64>,
    pub failures: i64,
    pub error: Option<String>,
}
pub struct JobWorker<'a> {
    jobs: &'a Jobs,
    concurrency: usize,
    interval: u64,
}
impl<'a> JobWorker<'a> {
    pub fn new(jobs: &'a Jobs, concurrency: usize, interval: u64) -> Result<Self> {
        ensure!(
            (1..=4).contains(&concurrency) && (1..=60).contains(&interval),
            "Invalid concurrency or interval"
        );
        Ok(Self {
            jobs,
            concurrency,
            interval,
        })
    }
    fn ready(job: &Job, status: Option<&PollStatus>, now: f64) -> bool {
        if job.acknowledged != 0
            || job.state == "completed"
            || status.is_some_and(|s| s.due.is_none())
        {
            return false;
        }
        if job.state == "paused" {
            return now >= job.deadline;
        }
        if matches!(job.state.as_str(), "ready" | "waiting")
            && (now >= job.deadline
                || now - job.progress >= job.terms["idle"].as_f64().unwrap_or_default())
        {
            return true;
        }
        status.and_then(|s| s.due).is_none_or(|d| now >= d)
    }
    async fn due(&self) -> Result<Vec<String>> {
        let ws = self.jobs.workspace();
        let rows = store::poll_order(&ws.db)
            .await?
            .into_iter()
            .map(Job::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let mut ids = vec![];
        for row in rows {
            if let Ok(job) = self.jobs.owned(row)
                && Self::ready(&job, self.schedule(&job).await?.as_ref(), ws.now())
            {
                ids.push(job.id)
            }
        }
        Ok(ids)
    }
    async fn schedule(&self, job: &Job) -> Result<Option<PollStatus>> {
        Ok(
            store::poll_status(&self.jobs.workspace().db, &job.id, job.generation)
                .await?
                .map(|(due, failures, error)| PollStatus {
                    due,
                    failures,
                    error,
                }),
        )
    }
    pub async fn status(&self, key: &str) -> Result<Option<PollStatus>> {
        self.schedule(&self.jobs.inspect(key).await?).await
    }
    async fn poll(&self, key: &str, stop: &CancellationToken) -> Result<bool> {
        let Some((_lock, job)) = self.jobs.claim(key).await? else {
            return Ok(true);
        };
        let ws = self.jobs.workspace();
        let previous = self.schedule(&job).await?;
        if stop.is_cancelled() || !Self::ready(&job, previous.as_ref(), ws.now()) {
            return Ok(false);
        }
        let (due, failures, error) = match self.jobs.advance_claimed(&job, stop).await {
            Ok(result) => {
                if stop.is_cancelled() || result.generation != job.generation {
                    return Ok(false);
                }
                (
                    (!result.settled()).then(|| ws.now() + self.interval as f64),
                    0,
                    None,
                )
            }
            Err(e) => {
                let failures = previous.map_or(0, |s| s.failures).saturating_add(1);
                let delay = (self.interval << ((failures - 1).clamp(0, 9))).min(300);
                let kind = if e.is::<GoalLimit>() {
                    "GoalLimit"
                } else if e.is::<DbErr>() || e.is::<sqlx::Error>() {
                    "DatabaseError"
                } else {
                    "RuntimeError"
                };
                (Some(ws.now() + delay as f64), failures, Some(kind))
            }
        };
        store::record_poll(&ws.db, key, job.generation, due, failures, error).await?;
        Ok(false)
    }
    pub async fn tick(&self, stop: &CancellationToken) -> Result<()> {
        let results = stream::iter(self.due().await?)
            .map(|key| async move { self.poll(&key, stop).await })
            .buffer_unordered(self.concurrency)
            .collect::<Vec<_>>()
            .await;
        for result in results {
            result?;
        }
        Ok(())
    }
    pub async fn run(&self, stop: &CancellationToken) -> Result<()> {
        let mut running = FuturesUnordered::new();
        let mut active = HashSet::new();
        let mut busy = HashMap::new();
        while !stop.is_cancelled() {
            let now = self.jobs.workspace().now();
            busy.retain(|_, until| *until > now);
            for key in self.due().await? {
                if running.len() >= self.concurrency || stop.is_cancelled() {
                    break;
                }
                if !busy.contains_key(&key) && active.insert(key.clone()) {
                    running.push(async move {
                        let result = self.poll(&key, stop).await;
                        (key, result)
                    });
                }
            }
            tokio::select! {
            _=stop.cancelled()=>break,
            _=tokio::time::sleep(Duration::from_secs(self.interval))=>{},
            Some((key,result))=running.next(),if !running.is_empty()=>{
            active.remove(&key);
            if result?{busy.insert(key,self.jobs.workspace().now()+self.interval as f64);}
            }
            }
        }
        while let Some((_, result)) = running.next().await {
            result?;
        }
        Ok(())
    }
}
