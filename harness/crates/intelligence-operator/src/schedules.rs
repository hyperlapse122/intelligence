//! Persistent interval cursors. Only the latest missed occurrence is queued.
use super::*;
use intelligence_database::{
    entities::operator::schedule_reviews, operator_store::ScheduleStore, sqlite_connection,
};
use sqlx::SqlitePool;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terms {
    pub id: String,
    pub goal: String,
    pub interval: i64,
    pub due: i64,
    pub expires: i64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub terms: Terms,
    pub space: String,
    pub principal: String,
    pub endpoint: String,
    pub route: String,
    pub decision: String,
}
#[derive(Debug)]
pub struct Occurrence {
    pub id: String,
    pub goal: String,
    pub at: i64,
}
pub struct Schedule(ScheduleStore);

impl Schedule {
    pub async fn open(db: SqlitePool, runner: &Runner, principal: &str) -> Result<Self> {
        ensure!(!principal.trim().is_empty(), "Expected operator");
        intelligence_database::sqlite(&db).await?;
        Ok(Self(
            ScheduleStore::open(
                sqlite_connection(&db),
                &runner.space,
                principal,
                &runner.endpoint,
                &runner.route,
            )
            .await?
            .context("Wrong schedule space")?,
        ))
    }
    pub async fn propose(&self, t: &Terms) -> Result<()> {
        ensure!(
            valid_id(&t.id)
                && t.id.len() <= 32
                && !t.goal.trim().is_empty()
                && t.goal.len() <= 16384
                && t.interval > 0
                && t.due >= 0
                && t.expires > t.due,
            "Invalid schedule"
        );
        self.0
            .propose(&t.id, &t.goal, t.interval, t.due, t.expires)
            .await?;
        Ok(())
    }
    fn review_from_row(&self, row: &schedule_reviews::Model) -> Review {
        Review {
            terms: Terms {
                id: row.id.clone(),
                goal: row.goal.clone(),
                interval: row.interval,
                due: row.first_due,
                expires: row.expires,
            },
            space: row.tenant.clone(),
            principal: row.principal.clone(),
            endpoint: row.endpoint.clone(),
            route: self.0.route().into(),
            decision: row.decision.clone(),
        }
    }
    pub async fn review(&self, id: &str) -> Result<Review> {
        let row = self
            .0
            .review(id)
            .await?
            .context("Unknown schedule review")?;
        Ok(self.review_from_row(&row))
    }
    pub async fn decide(&self, r: &Review, approve: bool) -> Result<()> {
        let row = self
            .0
            .review(&r.terms.id)
            .await?
            .context("Unknown schedule review")?;
        ensure!(
            self.review_from_row(&row) == *r
                && (r.decision == "pending" || (!approve && r.decision == "approved")),
            "Stale decision"
        );
        ensure!(self.0.decide(&row, approve).await?, "Concurrent decision");
        Ok(())
    }
    async fn allowed(&self, task: &Occurrence, now: i64) -> Result<bool> {
        Ok(self.0.allowed(&task.id, &task.goal, task.at, now).await?)
    }
    pub async fn due(&self, now: i64) -> Result<Vec<Occurrence>> {
        Ok(self
            .0
            .due(now)
            .await?
            .into_iter()
            .filter_map(|row| {
                Some(Occurrence {
                    id: row.id,
                    goal: row.goal,
                    at: row.active?,
                })
            })
            .collect())
    }
    pub async fn tick(&self, runner: &Runner) -> Result<Vec<Value>> {
        ensure!(
            self.0
                .matches_runner(&runner.space, &runner.endpoint, &runner.route),
            "Wrong schedule runner"
        );
        let now = || -> Result<i64> {
            Ok(SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_secs()
                .try_into()?)
        };
        let mut results = vec![];
        for task in self.due(now()?).await? {
            let id = format!("s_{}_{}", task.id, task.at);
            ensure!(self.allowed(&task, now()?).await?, "Schedule revoked");
            let mut view = match runner.create_or_resume(&id, &task.goal).await {
                // The run was deleted or expired. The next occurrence gets its own.
                Err(error) if is_gone(&error) => {
                    self.0.finish(&task.id, task.at).await?;
                    continue;
                }
                view => view?,
            };
            while view["run"]["status"] == "Ready" {
                ensure!(self.allowed(&task, now()?).await?, "Schedule revoked");
                view = runner.step(&id, version(&view)?).await?;
            }
            let state = &view["run"]["status"];
            if state == "Cancelled" || state == "Exhausted" || state.get("Completed").is_some() {
                self.0.finish(&task.id, task.at).await?;
            }
            results.push(view)
        }
        Ok(results)
    }
}
#[cfg(test)]
fn signer() -> crate::Signer {
    crate::Signer::new("test", "local", "k1", &"A".repeat(43), &"A".repeat(43)).unwrap()
}

#[cfg(test)]
#[tokio::test]
async fn schedule_authority_and_restart() -> Result<()> {
    let db = SqlitePool::connect("sqlite::memory:").await?;
    let runner = Runner::new("https://example.invalid", signer(), "one", "default")?;
    let s = Schedule::open(db.clone(), &runner, "me").await?;
    s.propose(&Terms {
        id: "daily".into(),
        goal: "report".into(),
        interval: 60,
        due: 10,
        expires: 300,
    })
    .await?;
    assert!(s.due(100).await?.is_empty());
    let r = s.review("daily").await?;
    let mut edited = r.clone();
    edited.terms.goal = "changed".into();
    assert!(s.decide(&edited, true).await.is_err());
    s.decide(&r, true).await?;
    assert!(s.decide(&r, true).await.is_err());
    assert_eq!(s.due(160).await?[0].at, 130);
    let restored = Schedule::open(db.clone(), &runner, "me").await?;
    assert_eq!(restored.due(230).await?[0].at, 130);
    assert!(
        Schedule::open(db, &runner, "other")
            .await?
            .due(230)
            .await?
            .is_empty()
    );
    assert!(restored.due(300).await?.is_empty());
    restored
        .decide(&restored.review("daily").await?, false)
        .await?;
    assert!(s.due(235).await?.is_empty());
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn another_route_cannot_claim_an_occurrence_or_review_it() -> Result<()> {
    let db = SqlitePool::connect("sqlite::memory:").await?;
    let runner = Runner::new("https://example.invalid", signer(), "one", "alpha")?;
    let alpha = Schedule::open(db.clone(), &runner, "sam").await?;
    let other = Runner::new("https://example.invalid", signer(), "one", "beta")?;
    let beta = Schedule::open(db.clone(), &other, "sam").await?;
    let foreign = Runner::new("https://example.invalid", signer(), "two", "alpha")?;
    assert!(Schedule::open(db, &foreign, "sam").await.is_err());

    alpha
        .propose(&Terms {
            id: "daily".into(),
            goal: "report".into(),
            interval: 60,
            due: 10,
            expires: 300,
        })
        .await?;
    let review = alpha.review("daily").await?;
    assert!(beta.review("daily").await.is_err());
    assert!(beta.decide(&review, true).await.is_err());
    alpha.decide(&review, true).await?;
    assert!(beta.due(70).await?.is_empty());
    assert_eq!(alpha.due(160).await?[0].at, 130);
    Ok(())
}
