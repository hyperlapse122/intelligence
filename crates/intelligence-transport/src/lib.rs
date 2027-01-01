//! Trusted operator for versioned, space-bound runs.
use anyhow::{Context, Result, ensure};
use intelligence_core::space::valid_id;
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
pub struct Runner {
    pub endpoint: String,
    pub space: String,
    pub route: String,
    token: String,
    client: Client,
    origin: String,
}

impl Runner {
    pub fn new(endpoint: &str, token: &str, space: &str, route: &str) -> Result<Self> {
        let url = Url::parse(endpoint)?;
        ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Invalid service URL"
        );
        ensure!(
            url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
            "Expected HTTPS or loopback"
        );
        ensure!(
            valid_id(space)
                && valid_id(route)
                && token.len() >= 32
                && token.bytes().all(|c| c.is_ascii_graphic()),
            "Invalid operator credentials"
        );
        let endpoint = endpoint.trim_end_matches('/').to_owned();
        Ok(Self {
            origin: endpoint.clone(),
            endpoint,
            space: space.into(),
            route: route.into(),
            token: token.into(),
            client: Client::builder()
                .timeout(Duration::from_secs(90))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
    fn request(&self, id: &str, action: &str) -> Result<RequestBuilder> {
        ensure!(
            valid_id(id) && self.endpoint == self.origin,
            "Invalid run or changed origin"
        );
        let url = format!("{}/runs/{id}{action}", self.origin);
        let builder = if action.is_empty() {
            self.client.get(url)
        } else {
            self.client.post(url)
        };
        Ok(builder
            .bearer_auth(&self.token)
            .header("X-Intelligence-Space", &self.space))
    }
    async fn parse(response: Response) -> Result<Value> {
        ensure!(
            response.status().is_success(),
            "Run service returned {}",
            response.status()
        );
        let view: Value = response.json().await?;
        ensure!(
            view["version"].is_i64() && view["run"].is_object(),
            "Invalid run response"
        );
        Ok(view)
    }
    pub async fn read(&self, id: &str) -> Result<Value> {
        Self::parse(self.request(id, "")?.send().await?).await
    }
    pub async fn create_or_resume(&self, id: &str, goal: &str) -> Result<Value> {
        ensure!(
            valid_id(id)
                && self.endpoint == self.origin
                && !goal.trim().is_empty()
                && goal.len() <= 16384,
            "Invalid run or goal"
        );
        let response = self
            .client
            .post(format!("{}/runs/{id}", self.origin))
            .bearer_auth(&self.token)
            .header("X-Intelligence-Space", &self.space)
            .json(&json!({"goal":goal,"route":self.route}))
            .send()
            .await?;
        let view = if response.status() == StatusCode::CONFLICT {
            self.read(id).await?
        } else {
            Self::parse(response).await?
        };
        ensure!(
            view["run"]["messages"][1]["content"] == goal
                && view["run"]["route"]["alias"].as_str().unwrap_or("default") == self.route,
            "Run terms changed"
        );
        Ok(view)
    }
    async fn transition(
        &self,
        id: &str,
        version: i64,
        action: &str,
        receipt: Option<&str>,
    ) -> Result<Value> {
        ensure!(version >= 0, "Invalid revision");
        let mut req = self
            .request(id, action)?
            .header("If-Match", format!("\"{version}\""));
        if let Some(output) = receipt {
            ensure!(
                !output.is_empty() && output.len() <= 16384,
                "Invalid receipt"
            );
            req = req.body(output.to_owned());
        }
        Self::parse(req.send().await?).await
    }
    pub async fn step(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, "/step", None).await
    }
    pub async fn approve(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, "/approve", None).await
    }
    pub async fn reject(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, "/reject", None).await
    }
    pub async fn compact(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, "/compact", None).await
    }
    pub async fn retry(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, "/retry", None).await
    }
    pub async fn cancel(&self, id: &str, version: i64) -> Result<Value> {
        self.transition(id, version, "/cancel", None).await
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
            .transition(id, version(reviewed)?, "/approve", None)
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
        self.transition(id, version(claim)?, "/receipt", Some(output))
            .await
    }
}
pub fn version(view: &Value) -> Result<i64> {
    view["version"].as_i64().context("Missing run version")
}
