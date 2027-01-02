use anyhow::{Result, bail};
use intelligence_learning::Reviews;
use intelligence_local::{Budget, Workspace};
use serde_json::{Value, json};
use std::path::Path;

fn budget(ws: &Workspace, review: bool) -> Result<Budget> {
    Budget::new(
        ws.clone(),
        50,
        50,
        serde_json::from_value(json!({"mock":{"input":1_000_000,"output":1_000_000}}))?,
        review,
    )
}
fn completed() -> Value {
    json!({"version":1,"run":{"status":{"Completed":"answer"},"tokens":1,"messages":[],"omitted_messages":0}})
}
async fn setup(root: &Path) -> Result<(Workspace, Reviews)> {
    let db = root.join("workspace.db");
    let history = intelligence_storage::Workspace::open(db.to_str().unwrap(), "one")
        .await
        .unwrap();
    history.record("run", &completed(), 0).await.unwrap();
    let ws = Workspace::open(&db, "one").await?;
    let cfg = json!({"tenant":"one","learning":{"directory":root.join("state")}});
    let reviews = Reviews::new(budget(&ws, true)?, &cfg).await?;
    Ok((ws, reviews))
}
fn response() -> Value {
    json!({"model":"mock","usage":{"prompt_tokens":5,"completion_tokens":3},"choices":[{"finish_reason":"stop","message":{"content":r##"{"content":"# New"}"##}}]})
}
async fn unexpected(_: String, _: String) -> Result<Value> {
    panic!("unexpected review request")
}

#[tokio::test]
async fn completion_review_replays_and_bills_once_on_separate_ledger() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (ws, reviews) = setup(root.path()).await?;
    let (_, draft) = reviews
        .drive(
            &ws,
            "run",
            "guide",
            || async { Ok(json!({"run":{"status":"Approval"}})) },
            unexpected,
        )
        .await?;
    assert!(draft.is_none());
    let (_, draft) = reviews
        .drive(
            &ws,
            "run",
            "guide",
            || async { Ok(completed()) },
            |answer, current| async move {
                assert_eq!(answer, "answer");
                assert!(current.is_empty());
                Ok(response())
            },
        )
        .await?;
    let id = draft.unwrap();
    assert_eq!(
        reviews
            .after_success("run", "guide", unexpected)
            .await?
            .as_ref(),
        Some(&id)
    );
    assert_eq!(reviews.store.inspect(&id).await?["status"], "pending");
    assert!(
        reviews.store.approved_config().await?["skills"]
            .get("guide")
            .is_none()
    );
    let costs: Vec<i64> = sqlx::query_scalar("SELECT actual FROM review_charges")
        .fetch_all(ws.pool())
        .await?;
    assert_eq!(costs, [8]);
    assert!(
        reviews
            .after_success("run", "another", unexpected)
            .await
            .is_err()
    );
    budget(&ws, false)?.reserve("ordinary", 0).await?;
    reviews.store.approve(&id).await?;
    assert!(reviews.store.approved_config().await?["skills"]["guide"].is_object());
    Ok(())
}
#[tokio::test]
async fn interruption_retains_reservation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (ws, reviews) = setup(root.path()).await?;
    let err = reviews
        .after_success("run", "guide", |_, _| async { bail!("timeout") })
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "timeout");
    assert!(
        reviews
            .after_success("run", "guide", unexpected)
            .await
            .is_err()
    );
    let row: (i64, Option<i64>) = sqlx::query_as("SELECT reserved,actual FROM review_charges")
        .fetch_one(ws.pool())
        .await?;
    assert_eq!(row, (50, None));
    assert!(reviews.store.list("pending").await?.is_empty());
    Ok(())
}
#[tokio::test]
async fn changed_base_blocks_cached_and_live_suggestions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (_, reviews) = setup(root.path()).await?;
    let err = reviews
        .after_success("run", "guide", |_, _| async {
            let manual = reviews.store.propose("guide", "changed", "manual").await?;
            reviews.store.approve(&manual).await?;
            Ok(response())
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("changed during review"));
    assert!(
        reviews
            .after_success("run", "guide", unexpected)
            .await
            .is_err()
    );
    assert!(reviews.store.list("pending").await?.is_empty());
    Ok(())
}
#[tokio::test]
async fn refuses_wrong_ledger_workspace_and_tool_calls() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (ws, reviews) = setup(root.path()).await?;
    let cfg = json!({"tenant":"one","learning":{"directory":root.path().join("state")}});
    assert!(Reviews::new(budget(&ws, false)?, &cfg).await.is_err());
    let other = Workspace::open(root.path().join("workspace.db"), "one").await?;
    assert!(
        reviews
            .drive(
                &other,
                "run",
                "guide",
                || async { panic!("wrong workspace") },
                unexpected
            )
            .await
            .is_err()
    );
    let err = reviews
        .after_success("run", "guide", |_, _| async {
            let mut reply = response();
            reply["choices"][0]["message"]["tool_calls"] = json!([{}]);
            Ok(reply)
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("tool-bearing"));
    assert!(reviews.store.list("pending").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn no_suggestion_is_durable_and_bound_to_destination() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (ws, reviews) = setup(root.path()).await?;
    let result = reviews
        .after_success("run", "guide", |_, _| async {
            let mut reply = response();
            reply["choices"][0]["message"]["content"] = json!(r#"{"content":null}"#);
            Ok(reply)
        })
        .await?;
    assert!(result.is_none());
    drop(reviews);
    let (_, reopened) = setup(root.path()).await?;
    assert!(
        reopened
            .after_success("run", "guide", unexpected)
            .await?
            .is_none()
    );
    let changed = Reviews::new(
        budget(&ws, true)?,
        &json!({"tenant":"one","learning":{"directory":root.path().join("other")}}),
    )
    .await?;
    assert!(
        changed
            .after_success("run", "guide", unexpected)
            .await
            .unwrap_err()
            .to_string()
            .contains("destination changed")
    );
    Ok(())
}
