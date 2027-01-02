use super::*;
use intelligence_local::{Budget, Workspace};

pub struct Reviews {
    pub store: ProposalStore,
    budget: Budget,
    workspace: Workspace,
    db: DatabaseConnection,
}

// Persisted review keys use json.dumps defaults, including escaped UTF-16.
fn quote(input: &str) -> String {
    let mut result = String::new();
    for c in json!(input).to_string().chars() {
        if (' '..='~').contains(&c) {
            result.push(c)
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                result.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    result
}

fn suggestion(response: &Value) -> Result<Option<String>> {
    let choice = &response["choices"][0];
    let message = &choice["message"];
    let calls = &message["tool_calls"];
    ensure!(
        choice["finish_reason"] == "stop"
            && (calls.is_null() || calls.as_array().is_some_and(Vec::is_empty)),
        "Incomplete or tool-bearing review"
    );
    let output: Value = serde_json::from_str(
        message["content"]
            .as_str()
            .context("Missing review content")?,
    )?;
    ensure!(
        output
            .as_object()
            .is_some_and(|o| o.len() == 1 && o.contains_key("content")),
        "Unexpected review response"
    );
    if output["content"].is_null() {
        return Ok(None);
    }
    Ok(Some(
        output["content"]
            .as_str()
            .filter(|s| valid_content(s))
            .context("Invalid review content")?
            .to_owned(),
    ))
}

impl Reviews {
    pub async fn new(budget: Budget, config: &Value) -> Result<Self> {
        let workspace = budget
            .review_workspace()
            .filter(|w| Some(w.tenant()) == config["tenant"].as_str())
            .context("Expected a tenant-matched review budget")?
            .clone();
        let store = ProposalStore::open(config).await?;
        intelligence_database::sqlite(workspace.pool()).await?;
        let db = sqlite_connection(workspace.pool());
        Ok(Self {
            db,
            store,
            budget,
            workspace,
        })
    }

    /// Run an opted-in task and review only a completed result from this workspace.
    pub async fn drive<D, G>(
        &self,
        workspace: &Workspace,
        run_id: &str,
        skill: &str,
        drive: impl FnOnce() -> D,
        gateway: impl FnOnce(String, String) -> G,
    ) -> Result<(Value, Option<String>)>
    where
        D: Future<Output = Result<Value>>,
        G: Future<Output = Result<Value>>,
    {
        ensure!(
            workspace.same_instance(&self.workspace) && valid_name(skill),
            "Review requires the same workspace and a selected skill"
        );
        let view = drive().await?;
        let proposal = if view["run"]["status"].get("Completed").is_some() {
            self.after_success(run_id, skill, gateway).await?
        } else {
            None
        };
        Ok((view, proposal))
    }

    pub async fn after_success<G>(
        &self,
        run_id: &str,
        skill: &str,
        gateway: impl FnOnce(String, String) -> G,
    ) -> Result<Option<String>>
    where
        G: Future<Output = Result<Value>>,
    {
        ensure!(valid_name(skill), "Invalid review skill");
        let (version, status) = store::latest_history(&self.db, run_id)
            .await?
            .context("Unknown source")?;
        let status: Value = serde_json::from_str(status.as_deref().unwrap_or_default())?;
        let answer = status
            .get("Completed")
            .context("Review requires a completed source")?
            .as_str()
            .filter(|s| valid_content(s))
            .context("Review source exceeds the accepted bounds")?;
        let operation = digest(&format!(
            r#"["review-v1", {}, {}, {}, "{}", {}, {}]"#,
            quote(self.workspace.tenant()),
            quote(run_id),
            version,
            digest(answer),
            quote(skill),
            quote(self.store.directory.to_str().context("Invalid directory")?)
        ));
        let cached = store::review(&self.db, run_id, skill).await?;
        let (revision, base, content) = if let Some(cached) = cached {
            ensure!(
                cached.operation.as_deref() == Some(operation.as_str()),
                "Review source or destination changed"
            );
            (
                cached.revision.unwrap_or_default(),
                cached.base_digest.unwrap_or_default(),
                cached.suggestion,
            )
        } else {
            let tx = self.store.db.begin().await?;
            let (rev, current) = self.store.active(&tx, skill).await?;
            tx.commit().await?;
            ensure!(current.len() <= MAX, "Skill too large for review");
            // A failed request retains its reservation. Successful usage is billed even
            // when the response is subsequently rejected by the review parser.
            self.budget.reserve(&operation, 0).await?;
            let response = gateway(answer.to_owned(), current.clone()).await?;
            let usage = &response["usage"];
            let cached = &usage["prompt_tokens_details"];
            let entry = json!({"model":response["model"],"prompt_tokens":usage["prompt_tokens"],"completion_tokens":usage["completion_tokens"],
                "cache_read_tokens":cached["cached_tokens"],"cache_write_tokens":cached["cache_write_tokens"]});
            self.budget
                .settle(
                    &operation,
                    &json!({"version":0,"run":{"usage":[]}}),
                    &json!({"run":{"usage":[entry]}}),
                )
                .await?;
            let content = suggestion(&response)?.filter(|s| *s != current);
            let base = digest(&current);
            store::insert_review(
                &self.db,
                run_id,
                skill,
                &operation,
                rev,
                &base,
                content.as_deref(),
            )
            .await?;
            (rev, base, content)
        };
        match content {
            Some(text) => Ok(Some(
                self.store
                    .propose_at(skill, &text, &operation, Some((revision, base)))
                    .await?,
            )),
            None => Ok(None),
        }
    }
}
