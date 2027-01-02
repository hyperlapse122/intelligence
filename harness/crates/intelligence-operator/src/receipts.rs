use super::*;
use intelligence_database::{
    entities::operator::operator_approvals, operator_store::ReceiptStore, sqlite_connection,
};
use intelligence_integrations::policy::{Policy, Review};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

// The legacy journal uses sorted JSON with spaces and escaped UTF-16.
fn canonical(v: &Value) -> String {
    match v {
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(o) => {
            let mut keys = o.keys().collect::<Vec<_>>();
            keys.sort();
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|k| format!("{}: {}", canonical(&json!(k)), canonical(&o[k])))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        _ => {
            let mut out = String::new();
            for c in v.to_string().chars() {
                if c < '\x7f' {
                    out.push(c)
                } else {
                    for n in c.encode_utf16(&mut [0; 2]) {
                        out.push_str(&format!("\\u{n:04x}"));
                    }
                }
            }
            out
        }
    }
}

fn key(runner: &Runner, id: &str, revision: i64, call: &Value) -> String {
    let data = canonical(&json!([runner.endpoint, runner.space, id, revision, call]));
    format!("{:x}", Sha256::digest(data.as_bytes()))
}

pub struct Journal(ReceiptStore);
impl Journal {
    pub async fn open(pool: SqlitePool) -> Result<Self> {
        intelligence_database::sqlite(&pool).await?;
        Ok(Self(ReceiptStore(sqlite_connection(&pool))))
    }

    pub async fn execute<F: Fn() -> Result<Value>>(
        &self,
        runner: &Runner,
        policy: &Policy<F>,
        review: &Review<'_>,
        approval: &Value,
    ) -> Result<Value> {
        ensure!(
            review.config["tenant"] == runner.space && review.endpoint == runner.endpoint,
            "Mismatched review owner"
        );
        let (_, call) = policy.verify(approval, review).await?;
        let tool = call["name"].as_str().context("Missing tool")?;
        let id = review.run_id;
        let claimed = runner.claim(id, review.reviewed).await?;
        let rev = version(&claimed)?;
        let op = key(runner, id, rev, &call);
        self.0
            .register(
                operator_approvals::Model {
                    key: op.clone(),
                    tenant: Some(runner.space.clone()),
                    principal: Some(review.principal.into()),
                    tool: Some(tool.into()),
                    issued: approval["issued"].as_i64(),
                    expires: approval["expires"].as_i64(),
                    signature: approval["signature"].as_str().map(str::to_owned),
                },
                id,
                rev,
            )
            .await?;
        let (settings, verified) = policy.verify(approval, review).await?;
        ensure!(verified == call, "Tool changed");
        let args = &call["args"];
        let output = match tool {
            "skill_read" | "skill_list" | "mcp_call" | "mcp_list" => {
                intelligence_tools::extensions::execute_with_oauth(
                    &settings,
                    tool,
                    args,
                    &op,
                    |server| {
                        let name = args["server"].as_str().context("Missing server")?;
                        let (_, token) = review
                            .credentials
                            .iter()
                            .find(|(id, _)| *id == name)
                            .context("Unknown server")?;
                        token.authorization_header(server)
                    },
                )
                .await?
            }
            "skill_propose" => intelligence_learning::execute(&settings, tool, args, &op).await?,
            file if file.starts_with("file_") => {
                intelligence_storage::files::execute(&settings, tool, args, &op).await?
            }
            "sandbox_exec" => {
                intelligence_tools::sandbox::execute(&settings["sandbox"], tool, args, &op)?
            }
            _ => intelligence_integrations::execute(&settings, tool, args, &op).await?,
        };
        self.record(&op, &output, None).await?;
        runner.deliver(id, &claimed, &output).await
    }

    async fn record(&self, op: &str, output: &str, reviewer: Option<&str>) -> Result<()> {
        ensure!(
            self.0.record(op, output, reviewer).await?,
            "Receipt already settled"
        );
        Ok(())
    }

    pub async fn recover<F: Fn() -> Result<Value>>(
        &self,
        runner: &Runner,
        policy: &Policy<F>,
        principal: &str,
        id: &str,
        claim: &Value,
        finding: Option<&str>,
    ) -> Result<Value> {
        ensure!(
            claim["run"]["status"] == "External" && runner.read(id).await? == *claim,
            "Stale claim"
        );
        let call = &claim["run"]["pending"][0];
        let tool = call["name"].as_str().context("Missing tool")?;
        let grant = format!("reconcile:{tool}");
        let authorize = || -> Result<()> {
            let (_, rules) = policy.check_grant(principal, &grant)?;
            ensure!(rules["tenant"] == runner.space, "Wrong space");
            Ok(())
        };
        authorize()?;
        let revision = version(claim)?;
        let op = key(runner, id, revision, call);
        let (original, output) = self
            .0
            .find(&op, &runner.space, tool, id, revision)
            .await?
            .context("Unknown action receipt")?;
        let result = match (output, finding) {
            (Some(saved), None) => saved,
            (None, Some(text))
                if original != principal && !text.trim().is_empty() && text.len() <= 16384 =>
            {
                self.record(&op, text, Some(principal)).await?;
                text.to_owned()
            }
            _ => anyhow::bail!("Expected an independent finding for an unresolved action"),
        };
        authorize()?;
        runner.deliver(id, claim, &result).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cannot_overwrite_a_reconciled_action() -> Result<()> {
        let db = SqlitePool::connect("sqlite::memory:").await?;
        let journal = Journal::open(db.clone()).await?;
        sqlx::query("INSERT INTO receipts VALUES('a','r',2,NULL)")
            .execute(&db)
            .await?;
        journal.record("a", "verified", Some("reviewer")).await?;
        assert!(journal.record("a", "different", None).await.is_err());
        let saved: String = sqlx::query_scalar("SELECT output FROM receipts")
            .fetch_one(&db)
            .await?;
        assert_eq!(saved, "verified");
        assert_eq!(
            canonical(&json!({"z":"한","a":[1,true]})),
            r#"{"a": [1, true], "z": "\ud55c"}"#
        );
        Ok(())
    }

    #[tokio::test]
    async fn failed_audit_insert_leaves_receipt_unsettled() -> Result<()> {
        let db = SqlitePool::connect("sqlite::memory:").await?;
        let journal = Journal::open(db.clone()).await?;
        journal
            .0
            .register(
                operator_approvals::Model {
                    key: "action".into(),
                    tenant: Some("one".into()),
                    principal: Some("operator".into()),
                    tool: Some("file_read".into()),
                    issued: Some(1),
                    expires: Some(2),
                    signature: Some("signature".into()),
                },
                "run",
                2,
            )
            .await?;
        sqlx::query(
            "CREATE TRIGGER reject_review BEFORE INSERT ON receipt_reviews
            WHEN NEW.reviewer = 'blocked' BEGIN SELECT RAISE(ABORT, 'review rejected'); END",
        )
        .execute(&db)
        .await?;

        assert!(
            journal
                .record("action", "discard", Some("blocked"))
                .await
                .is_err()
        );
        assert_eq!(
            journal
                .0
                .find("action", "one", "file_read", "run", 2)
                .await?,
            Some(("operator".into(), None))
        );
        assert!(
            journal
                .0
                .find("action", "two", "file_read", "run", 2)
                .await?
                .is_none()
        );
        journal
            .record("action", "verified", Some("independent"))
            .await?;
        assert_eq!(
            journal
                .0
                .find("action", "one", "file_read", "run", 2)
                .await?,
            Some(("operator".into(), Some("verified".into())))
        );
        Ok(())
    }
}
