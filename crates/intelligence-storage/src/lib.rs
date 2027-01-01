//! SQLite-backed operator workspace compatible with existing workspace files.
pub mod files;
pub mod goals;

use hmac::{Hmac, Mac};
use intelligence_database::{
    orm::{DatabaseConnection, TransactionTrait},
    sqlite_connection,
    storage::{begin_write, workspace as repository},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::{str::FromStr, time::Duration};

pub struct Workspace {
    db: DatabaseConnection,
    tenant: String,
}
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub text: String,
    pub done: bool,
}

impl Workspace {
    pub async fn open(path: &str, tenant: &str) -> Result<Self, Box<dyn std::error::Error>> {
        if tenant.is_empty() {
            return Err("Missing tenant".into());
        }
        let options = SqliteConnectOptions::from_str(path)?
            .create_if_missing(true)
            .busy_timeout(Duration::from_secs(10));
        let pool = SqlitePool::connect_with(options).await?;
        Self::from_pool(pool, tenant).await
    }
    pub async fn from_pool(
        pool: SqlitePool,
        tenant: &str,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        if tenant.is_empty() {
            return Err("Missing tenant".into());
        }
        intelligence_database::sqlite(&pool).await?;
        let db = sqlite_connection(&pool);
        let tx = begin_write(&db).await?;
        let owner = repository::claim_owner(&tx, tenant).await?;
        if owner != tenant {
            return Err("Workspace belongs to another tenant".into());
        }
        tx.commit().await?;
        Ok(Self {
            db,
            tenant: tenant.to_owned(),
        })
    }
    pub async fn record(
        &self,
        run: &str,
        view: &serde_json::Value,
        now: i64,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let state = &view["run"];
        let version = view["version"].as_i64().ok_or("Invalid version")?;
        let tokens = state["tokens"].as_i64().ok_or("Invalid tokens")?;
        let omitted = state["omitted_messages"]
            .as_i64()
            .ok_or("Invalid omission")?;
        let messages = state["messages"].as_array().ok_or("Invalid messages")?;
        let status = &state["status"];
        let tx = self.db.begin().await?;
        repository::record_history(&tx, run, version, status.to_string(), tokens, now).await?;
        for (index, message) in messages.iter().enumerate() {
            let position = index as i64 + if index < 2 { 0 } else { omitted };
            repository::record_message(
                &tx,
                run,
                position,
                intelligence_core::journal::encode(&message)?,
            )
            .await?;
        }
        if let Some(answer) = status.get("Completed") {
            let message = serde_json::json!({"role":"assistant","content":answer});
            repository::record_message(
                &tx,
                run,
                messages.len() as i64 + omitted,
                intelligence_core::journal::encode(&message)?,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn transcript(
        &self,
        run: &str,
        search: &str,
        after: i64,
        limit: i64,
    ) -> Result<Vec<(i64, serde_json::Value)>, Box<dyn std::error::Error>> {
        if !(1..=500).contains(&limit) {
            return Err("Invalid page size".into());
        }
        let mut result = Vec::new();
        let mut cursor = after;
        const PAGE_SIZE: usize = 64;
        // Older databases may contain both compact and spaced JSON. Page before
        // filtering so matching rows after a nonmatching page are still visible.
        loop {
            let rows = repository::page_messages(&self.db, run, cursor, PAGE_SIZE).await?;
            for row in &rows {
                cursor = row.position;
                let raw = row.message.as_deref().unwrap_or_default();
                let value: serde_json::Value = serde_json::from_str(raw)?;
                if raw.contains(search)
                    || intelligence_core::journal::encode(&value)?.contains(search)
                    || value.to_string().contains(search)
                {
                    result.push((cursor, value));
                    if result.len() == limit as usize {
                        return Ok(result);
                    }
                }
            }
            if rows.len() < PAGE_SIZE {
                return Ok(result);
            }
        }
    }
    pub async fn accept(
        &self,
        source: &str,
        secret: &[u8],
        payload: &[u8],
        signature: &str,
        now: i64,
    ) -> Result<(String, String), Box<dyn std::error::Error>> {
        if source.is_empty() || secret.len() < 32 || payload.len() > 32768 || signature.len() != 64
        {
            return Err("Invalid event".into());
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(secret)?;
        mac.update(payload);
        mac.verify_slice(&hex::decode(signature)?)
            .map_err(|_| "Invalid event")?;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Event {
            id: String,
            at: i64,
            goal: String,
        }
        let event: Event = serde_json::from_slice(payload)?;
        if event.id.is_empty()
            || event.id.chars().count() > 128
            || event.goal.trim().is_empty()
            || event.goal.len() > 16384
            || now.abs_diff(event.at) > 300
        {
            return Err("Invalid or expired event".into());
        }
        let tx = self.db.begin().await?;
        repository::insert_event(&tx, source, &event.id, &event.goal).await?;
        let goal = repository::event(&tx, source, &event.id).await?;
        if goal != event.goal {
            return Err("Event ID reused with different content".into());
        }
        tx.commit().await?;
        Ok((self.event_id(source, &event.id), goal))
    }
    /// Resume an already accepted event without accepting an expired signature.
    pub async fn event(
        &self,
        source: &str,
        id: &str,
    ) -> Result<(String, String), Box<dyn std::error::Error>> {
        let goal = repository::event(&self.db, source, id).await?;
        Ok((self.event_id(source, id), goal))
    }
    fn event_id(&self, source: &str, id: &str) -> String {
        let identity = format!(
            "[{}, {}, {}]",
            python_json(&self.tenant),
            python_json(source),
            python_json(id)
        );
        hex::encode(Sha256::digest(identity.as_bytes()))
    }
    /// Give trusted host components access to the already tenant-bound database.
    pub fn pool(&self) -> &SqlitePool {
        self.db.get_sqlite_connection_pool()
    }
    pub async fn tasks(&self, run: &str) -> Result<(i64, Vec<Task>), Box<dyn std::error::Error>> {
        match repository::latest_tasks(&self.db, run).await? {
            Some(row) => Ok((
                row.revision,
                serde_json::from_str(row.items.as_deref().unwrap_or_default())?,
            )),
            None => Ok((0, vec![])),
        }
    }
    pub async fn reset_tasks(
        &self,
        run: &str,
        revision: i64,
    ) -> Result<i64, Box<dyn std::error::Error>> {
        self.replace_tasks(run, revision, &[]).await
    }
    pub async fn replace_tasks(
        &self,
        run: &str,
        revision: i64,
        items: &[Task],
    ) -> Result<i64, Box<dyn std::error::Error>> {
        if revision < 0
            || items.len() > 100
            || items
                .iter()
                .any(|i| i.text.is_empty() || i.text.chars().count() > 1000)
        {
            return Err("Invalid task list".into());
        }
        let next = revision.checked_add(1).ok_or("Invalid revision")?;
        if !repository::replace_tasks(&self.db, run, revision, next, serde_json::to_string(items)?)
            .await?
        {
            return Err("Stale task list".into());
        }
        Ok(next)
    }
}

fn python_json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if !(' '..='~').contains(&c) => {
                for u in c.encode_utf16(&mut [0; 2]).iter() {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn search_reads_both_encodings_across_pages() {
        let w = Workspace::open("sqlite::memory:", "a").await.unwrap();
        sqlx::query("WITH RECURSIVE seq(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM seq WHERE i<64) INSERT INTO messages SELECT 'r',i,'{}' FROM seq").execute(w.pool()).await.unwrap();
        for (pos, raw) in [
            (65, r#"{"role":"user","content":"a,b"}"#),
            (66, r#"{"role": "user", "content": "a,b"}"#),
        ] {
            sqlx::query("INSERT INTO messages VALUES('r',?,?)")
                .bind(pos)
                .bind(raw)
                .execute(w.pool())
                .await
                .unwrap();
        }
        for query in [r#""role": "user""#, r#""role":"user""#] {
            assert_eq!(w.transcript("r", query, -1, 2).await.unwrap().len(), 2);
            assert_eq!(w.transcript("r", query, 65, 1).await.unwrap()[0].0, 66);
        }
        assert!(w.transcript("r", "a, b", -1, 100).await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn records_history_with_compaction() {
        let workspace = Workspace::open("sqlite::memory:", "a").await.unwrap();
        for (version, omitted, body) in [(0, 0, "old"), (1, 1, "new")] {
            workspace.record("r", &serde_json::json!({"version":version,"run":{"tokens":5,"status":"Ready","omitted_messages":omitted,"messages":["system","user",body]}}), 10).await.unwrap();
        }
        assert_eq!(
            workspace.transcript("r", "", 1, 100).await.unwrap(),
            vec![(2, serde_json::json!("old")), (3, serde_json::json!("new"))]
        );
    }
    #[tokio::test]
    async fn existing_workspace_owner_cannot_change() {
        let path =
            std::env::temp_dir().join(format!("workspace-owner-{}.sqlite", std::process::id()));
        let url = format!("sqlite://{}", path.display());
        let a = Workspace::open(&url, "a").await.unwrap();
        assert!(Workspace::open(&url, "b").await.is_err());
        drop(a);
        assert!(Workspace::open(&url, "a").await.is_ok());
        std::fs::remove_file(path).unwrap();
    }
    #[tokio::test]
    async fn signed_event_replay_and_conflict() {
        let workspace = Workspace::open("sqlite::memory:", "a").await.unwrap();
        let key = b"12345678901234567890123456789012";
        let payload = br#"{"id":"x","at":100,"goal":"go"}"#;
        let signature = |data: &[u8]| {
            let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
            mac.update(data);
            hex::encode(mac.finalize().into_bytes())
        };
        let first = workspace
            .accept("web", key, payload, &signature(payload), 100)
            .await
            .unwrap();
        assert_eq!(first, workspace.event("web", "x").await.unwrap());
        assert!(workspace.event("other", "x").await.is_err());
        assert_eq!(
            first,
            workspace
                .accept("web", key, payload, &signature(payload), 100)
                .await
                .unwrap()
        );
        assert!(
            workspace
                .accept("web", key, payload, &signature(payload), 401)
                .await
                .is_err()
        );
        let changed = br#"{"id":"x","at":100,"goal":"new"}"#;
        assert!(
            workspace
                .accept("web", key, changed, &signature(changed), 100)
                .await
                .is_err()
        );
        assert!(
            workspace
                .accept("web", key, payload, &signature(changed), 100)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn revisions_reject_stale_writes() {
        let workspace = Workspace::open("sqlite::memory:", "a").await.unwrap();
        let items = [Task {
            text: "check".into(),
            done: false,
        }];
        assert_eq!(workspace.replace_tasks("r", 0, &items).await.unwrap(), 1);
        assert!(workspace.replace_tasks("r", 0, &[]).await.is_err());
        assert_eq!(workspace.tasks("r").await.unwrap(), (1, items.to_vec()));
        assert_eq!(workspace.reset_tasks("r", 1).await.unwrap(), 2);
        assert!(workspace.replace_tasks("r", 1, &items).await.is_err());
    }
    #[tokio::test]
    async fn concurrent_task_replacements_have_one_winner() {
        let path =
            std::env::temp_dir().join(format!("workspace-tasks-{}.sqlite", std::process::id()));
        let workspace = Workspace::open(&format!("sqlite://{}", path.display()), "a")
            .await
            .unwrap();
        let left = [Task {
            text: "left".into(),
            done: false,
        }];
        let right = [Task {
            text: "right".into(),
            done: true,
        }];
        let (first, second) = tokio::join!(
            workspace.replace_tasks("r", 0, &left),
            workspace.replace_tasks("r", 0, &right),
        );
        let winner = match (first, second) {
            (Ok(1), Err(error)) if error.to_string() == "Stale task list" => left,
            (Err(error), Ok(1)) if error.to_string() == "Stale task list" => right,
            results => {
                panic!("expected one accepted revision and one stale revision, got {results:?}")
            }
        };
        assert_eq!(workspace.tasks("r").await.unwrap(), (1, winner.to_vec()));
        workspace.pool().close().await;
        std::fs::remove_file(path).unwrap();
    }
}
