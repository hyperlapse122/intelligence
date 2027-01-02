//! Trusted operator for versioned, space-bound runs.
use anyhow::{Context, Result, ensure};
use harness_client::{Action, Client, StatusCode, http};
use serde_json::Value;

pub use harness_client::Signer;

#[derive(Clone)]
pub struct Runner {
    pub endpoint: String,
    /// The name that the harness uses for the space, `<app>_<space>`.
    pub space: String,
    pub route: String,
    client: Client<reqwest::Client>,
}

impl Runner {
    /// `space` is the app's own name for it, without the app id.
    pub fn new(endpoint: &str, signer: Signer, space: &str, route: &str) -> Result<Self> {
        let client = Client::new(http()?, signer, endpoint, space, route)?;
        Ok(Self {
            endpoint: client.endpoint().into(),
            space: client.space_id().into(),
            route: client.route().into(),
            client,
        })
    }
    /// The fields are what a person reviewed. Requests must go to the same place.
    fn client(&self) -> Result<&Client<reqwest::Client>> {
        ensure!(
            self.endpoint == self.client.endpoint()
                && self.space == self.client.space_id()
                && self.route == self.client.route(),
            "Changed origin, space or route"
        );
        Ok(&self.client)
    }
    pub async fn read(&self, id: &str) -> Result<Value> {
        Ok(self.client()?.read(id).await?)
    }
    pub async fn create_or_resume(&self, id: &str, goal: &str) -> Result<Value> {
        ensure!(
            !goal.trim().is_empty() && goal.len() <= 16384,
            "Invalid goal"
        );
        Ok(self.client()?.create_or_resume(id, goal).await?)
    }
    async fn transition(
        &self,
        id: &str,
        version: i64,
        action: Action,
        text: &str,
    ) -> Result<Value> {
        let version = u64::try_from(version).context("Invalid revision")?;
        Ok(self.client()?.act(id, action, version, text).await?)
    }
    pub async fn step(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, Action::Step, "").await
    }
    pub async fn approve(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, Action::Approve, "").await
    }
    pub async fn reject(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, Action::Reject, "").await
    }
    pub async fn compact(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, Action::Compact, "").await
    }
    pub async fn retry(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, Action::Retry, "").await
    }
    pub async fn cancel(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, Action::Cancel, "").await
    }
    pub async fn answer(&self, id: &str, reviewed: &Value, answer: &str) -> Result<Value> {
        ensure!(
            !answer.trim().is_empty()
                && answer.len() <= 16384
                && reviewed["run"]["pending"][0]["name"] == "ask_user",
            "Invalid answer"
        );
        let claim = self.claim(id, reviewed).await?;
        self.deliver(id, &claim, answer).await
    }
    pub async fn claim(&self, id: &str, reviewed: &Value) -> Result<Value> {
        ensure!(
            reviewed["run"]["status"] == "Approval"
                && reviewed["run"]["pending"][0].is_object()
                && self.read(id).await? == *reviewed,
            "Stale approval"
        );
        let claim = self
            .transition(id, version(reviewed)?, Action::Approve, "")
            .await?;
        ensure!(
            claim["run"]["status"] == "External"
                && claim["run"]["pending"][0] == reviewed["run"]["pending"][0],
            "Unexpected external claim"
        );
        Ok(claim)
    }
    pub async fn deliver(&self, id: &str, claim: &Value, output: &str) -> Result<Value> {
        let output = if output.is_empty() {
            "(empty result)"
        } else {
            &output[..output.floor_char_boundary(16384)]
        };
        self.transition(id, version(claim)?, Action::Receipt, output)
            .await
    }
}
/// Whether the run was deleted or expired, so that its id cannot start again.
pub fn is_gone(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<harness_client::Error<reqwest::Error>>(),
        Some(harness_client::Error::Status(StatusCode::GONE))
    )
}
pub fn version(view: &Value) -> Result<i64> {
    view["version"].as_i64().context("Missing run version")
}
