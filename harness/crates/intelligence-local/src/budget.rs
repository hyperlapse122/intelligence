use super::*;
use intelligence_core::usage::{Rates, charge};
use intelligence_database::local_store::budget::{self as store, Ledger};
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct GoalLimit;
impl std::fmt::Display for GoalLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Goal stopped or allowance exhausted")
    }
}
impl std::error::Error for GoalLimit {}

pub struct Budget {
    pub(crate) workspace: Workspace,
    pub(crate) review: bool,
    daily: i64,
    ceiling: i64,
    rates: BTreeMap<String, Rates>,
}
impl Budget {
    pub fn new(
        workspace: Workspace,
        daily: i64,
        ceiling: i64,
        rates: BTreeMap<String, Rates>,
        review: bool,
    ) -> Result<Self> {
        ensure!(
            [daily, ceiling]
                .into_iter()
                .all(|n| (1..=1_000_000_000_000).contains(&n)),
            "Invalid spending limits"
        );
        ensure!(rates.values().all(Rates::valid), "Invalid price");
        Ok(Self {
            workspace,
            daily,
            ceiling,
            rates,
            review,
        })
    }
    fn ledger(&self) -> Ledger {
        if self.review {
            Ledger::Review
        } else {
            Ledger::Run
        }
    }
    pub async fn goal_spend(db: &mut sqlx::SqliteConnection, goal: &str) -> Result<i64> {
        Ok(store::goal_spend_on_connection(db, goal).await?)
    }
    pub async fn reserve(&self, run: &str, version: i64) -> Result<()> {
        let day = self.workspace.now() as i64 / 86400;
        let tx = begin_write(&self.workspace.db).await?;
        if !self.review
            && let Some((goal, cap, state)) = store::run_goal(&tx, run).await?
            && (state != "active"
                || store::goal_spend(&tx, &goal)
                    .await?
                    .saturating_add(self.ceiling)
                    > cap)
        {
            return Err(GoalLimit.into());
        }
        let ledger = self.ledger();
        let spent = ledger.daily_spend(&tx, day).await?;
        ensure!(
            spent <= self.daily - self.ceiling,
            "Daily spending allowance exhausted"
        );
        ensure!(
            ledger.reserve(&tx, run, version, day, self.ceiling).await?,
            "Attempt already reserved. Reconcile its outcome before retrying."
        );
        tx.commit().await?;
        Ok(())
    }
    /// An unknown price retains the full reservation.
    pub async fn settle(&self, run: &str, before: &Value, after: &Value) -> Result<()> {
        let Some(actual) = charge(&self.rates, before, after) else {
            return Ok(());
        };
        let version = before["version"].as_i64().context("Missing version")?;
        self.ledger()
            .settle(&self.workspace.db, run, version, actual)
            .await?;
        Ok(())
    }
}
