use anyhow::Result;
use intelligence_learning::{ProposalStore, approved_config, digest, execute};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn config(root: &Path) -> Value {
    let file = root.join("SKILL.md");
    fs::write(&file, "# Baseline\n").unwrap();
    json!({"tenant":"one","learning":{"directory":root.join("state")},"skills":{"guide":{"path":file,"sha256":digest("# Baseline\n")}}})
}
async fn active(store: &ProposalStore) -> Result<String> {
    let config = store.approved_config().await?;
    intelligence_tools::extensions::execute(&config, "skill_read", &json!({"name":"guide"}), "read")
        .await
}
#[tokio::test]
async fn operator_activation_and_revision_checked_rollback() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path());
    let store = ProposalStore::open(&cfg).await?;
    let response = execute(
        &cfg,
        "skill_propose",
        &json!({"name":"guide","content":"# First\n"}),
        "first",
    )
    .await?;
    let first = serde_json::from_str::<Value>(&response)?["proposal"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(active(&store).await?, "# Baseline\n");
    let review = store.inspect(&first).await?;
    assert_eq!(review["status"], "pending");
    assert_eq!(
        review["diff"],
        "--- active/guide/SKILL.md\n+++ proposal/guide/SKILL.md\n@@ -1 +1 @@\n-# Baseline\n+# First\n"
    );
    let rev = store.approve(&first).await?;
    assert_eq!(active(&store).await?, "# First\n");
    let second = store.propose("guide", "# Second\n", "second").await?;
    let reopened = ProposalStore::open(&cfg).await?;
    assert_eq!(reopened.list("pending").await?[0]["id"], second);
    let next = reopened.approve(&second).await?;
    assert_eq!(active(&store).await?, "# Second\n");
    assert!(store.rollback("guide", Some(&first), rev).await.is_err());
    let restored = store.rollback("guide", Some(&first), next).await?;
    assert_eq!(active(&store).await?, "# First\n");
    store.rollback("guide", None, restored).await?;
    assert_eq!(active(&store).await?, "# Baseline\n");
    assert_eq!(
        store
            .history("guide")
            .await?
            .into_iter()
            .map(|v| v["proposal"].clone())
            .collect::<Vec<_>>(),
        [Value::Null, json!(first), json!(second), json!(first)]
    );
    Ok(())
}

#[tokio::test]
async fn replay_rejection_and_stale_base() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = ProposalStore::open(&config(root.path())).await?;
    let id = store.propose("new", "A", "key").await?;
    assert_eq!(id, store.propose("new", "A", "key").await?);
    assert!(store.propose("new", "B", "key").await.is_err());
    store.reject(&id).await?;
    assert!(store.approve(&id).await.is_err());
    assert!(
        store.approved_config().await?["skills"]
            .get("new")
            .is_none()
    );
    let stale = store.propose("guide", "stale", "old").await?;
    let current = store.propose("guide", "current", "new").await?;
    store.approve(&current).await?;
    assert!(store.approve(&stale).await.is_err());
    assert_eq!(active(&store).await?, "current");
    Ok(())
}

#[tokio::test]
async fn tenant_tool_and_pin_boundaries() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut cfg = config(root.path());
    let store = ProposalStore::open(&cfg).await?;
    let id = store.propose("new", "A", "key").await?;
    assert!(
        execute(&cfg, "skill_approve", &json!({"id":id}), "approve")
            .await
            .is_err()
    );
    assert!(
        store.inspect(&id).await?["diff"]
            .as_str()
            .unwrap()
            .ends_with("@@ -0,0 +1 @@\n+A\n\\ No newline at end of file\n")
    );
    store.approve(&id).await?;
    let pin = approved_config(&cfg).await?["skills"]["new"].clone();
    assert_eq!(
        pin["sha256"],
        "559aead08264d5795d3909718cdd05abd49572e84fe55590eef31a88a08fdffd"
    );
    fs::write(pin["path"].as_str().unwrap(), "modified")?;
    assert!(
        store
            .propose("new", "B", "later")
            .await
            .unwrap_err()
            .to_string()
            .contains("digest")
    );
    cfg["tenant"] = json!("two");
    assert!(approved_config(&cfg).await.is_err());
    Ok(())
}

#[tokio::test]
async fn independent_edits_merge_only_after_approval() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path());
    let store = ProposalStore::open(&cfg).await?;
    let base = store.propose("guide", "one\ntwo\nthree\n", "base").await?;
    store.approve(&base).await?;
    let a = store.propose("guide", "A\ntwo\nthree\n", "a").await?;
    let c = store.propose("guide", "one\ntwo\nC\n", "c").await?;
    let mut ids = [a, c];
    let draft = store.consolidate(&ids).await?;
    assert_eq!(
        draft,
        "89b9619f6d85485ec97e6f983358a760acbb92c8b2e7d8321123980170122495"
    );
    ids.reverse();
    let restored = ProposalStore::open(&cfg).await?;
    assert_eq!(restored.consolidate(&ids).await?, draft);
    ids.sort();
    assert_eq!(restored.inspect(&draft).await?["sources"], json!(ids));
    assert_eq!(active(&store).await?, "one\ntwo\nthree\n");
    let revision = restored.approve(&draft).await?;
    assert_eq!(active(&store).await?, "A\ntwo\nC\n");
    assert_eq!(store.list("merged").await?.len(), 2);
    assert!(store.list("pending").await?.is_empty());
    assert!(store.reject(&ids[0]).await.is_err());
    store.rollback("guide", Some(&base), revision).await?;
    assert_eq!(active(&store).await?, "one\ntwo\nthree\n");
    Ok(())
}

#[tokio::test]
async fn conflicts_duplicate_edits_and_revoked_sources() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = ProposalStore::open(&config(root.path())).await?;
    let a = store.propose("guide", "A", "a").await?;
    let b = store.propose("guide", "B", "b").await?;
    assert!(
        store
            .consolidate(&[a.clone(), b])
            .await
            .unwrap_err()
            .to_string()
            .contains("Conflicting")
    );
    let duplicate = store.propose("guide", "A", "duplicate").await?;
    let draft = store.consolidate(&[a.clone(), duplicate]).await?;
    store.reject(&a).await?;
    assert!(store.approve(&draft).await.is_err());
    assert_eq!(active(&store).await?, "# Baseline\n");
    Ok(())
}
