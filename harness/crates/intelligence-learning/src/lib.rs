//! Tenant-bound skill proposals and operator-controlled activation.
use anyhow::{Context, Result, ensure};
use intelligence_database::{
    entities::learning::proposals::Model as Proposal,
    learning_store as store,
    orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait},
    sqlite_connection,
    storage::begin_write,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
mod edits;
mod reviews;
pub use reviews::Reviews;

const MAX: usize = 16384;
pub fn digest(content: &str) -> String {
    format!("{:x}", Sha256::digest(content))
}
fn valid_name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn valid_content(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= MAX
}

pub async fn execute(config: &Value, name: &str, args: &Value, key: &str) -> Result<String> {
    ensure!(name == "skill_propose", "Unknown learning tool");
    let id = ProposalStore::open(config)
        .await?
        .propose(
            args["name"].as_str().context("Invalid skill name")?,
            args["content"].as_str().context("Invalid skill content")?,
            key,
        )
        .await?;
    Ok(format!(
        r#"{{"proposal": "{id}", "message": "Submitted for operator review"}}"#
    ))
}

pub async fn approved_config(config: &Value) -> Result<Value> {
    if config.get("learning").is_none() {
        return Ok(config.clone());
    }
    ProposalStore::open(config).await?.approved_config().await
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(path)?;
    Ok(())
}

fn read_skill(pin: &Value) -> Result<String> {
    let path = Path::new(pin["path"].as_str().context("Missing skill path")?);
    ensure!(
        path.is_absolute() && path.file_name().is_some_and(|s| s == "SKILL.md") && path.is_file(),
        "Expected an absolute SKILL.md file path"
    );
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() <= 256 * 1024,
        "Configured skill file is too large"
    );
    let content = String::from_utf8(data)?;
    ensure!(
        pin["sha256"] == digest(&content),
        "Configured skill file no longer matches its digest"
    );
    Ok(content)
}

async fn proposal(db: &DatabaseTransaction, id: &str) -> Result<Proposal> {
    store::proposal_with_state(db, id)
        .await?
        .context("Proposal was not found")
}

fn require_pending(proposal: &Proposal) -> Result<()> {
    ensure!(
        proposal.status == "pending",
        "Proposal has already been reviewed"
    );
    Ok(())
}

async fn activate(tx: DatabaseTransaction, name: &str, id: Option<&str>) -> Result<i64> {
    let revision = store::insert_activation(&tx, name, id).await?;
    tx.commit().await?;
    Ok(revision)
}

pub struct ProposalStore {
    config: Value,
    directory: PathBuf,
    db: DatabaseConnection,
}
impl ProposalStore {
    pub async fn open(config: &Value) -> Result<Self> {
        let tenant = config
            .get("tenant")
            .map_or(Some(""), Value::as_str)
            .context("Learning tenant must be a string")?;
        let directory: PathBuf = Path::new(
            config["learning"]["directory"]
                .as_str()
                .context("Missing learning directory")?,
        )
        .components()
        .collect();
        ensure!(
            directory.is_absolute(),
            "Learning state directory must be absolute"
        );
        private_dir(&directory)?;
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(directory.join("learning.sqlite3"))
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await?;
        intelligence_database::sqlite(&pool).await?;
        let db = sqlite_connection(&pool);
        let tx = begin_write(&db).await?;
        let owner = store::claim_owner(&tx, tenant).await?;
        ensure!(
            owner == tenant,
            "Learning state belongs to a different tenant"
        );
        tx.commit().await?;
        Ok(Self {
            config: config.clone(),
            directory,
            db,
        })
    }

    fn path(&self, hash: &str) -> Result<PathBuf> {
        ensure!(
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
            "Invalid stored skill digest"
        );
        Ok(self.directory.join("versions").join(hash).join("SKILL.md"))
    }
    fn pin(&self, hash: &str) -> Result<Value> {
        Ok(json!({"path":self.path(hash)?,"sha256":hash}))
    }
    fn publish(&self, p: &Proposal) -> Result<()> {
        ensure!(
            digest(&p.content) == p.digest,
            "Stored skill content no longer matches its digest"
        );
        let dest = self.path(&p.digest)?;
        let dir = dest.parent().context("Missing version directory")?;
        private_dir(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(p.content.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(dest)?;
        Ok(())
    }
    fn baseline(&self, name: &str) -> Result<String> {
        match &self.config["skills"][name] {
            Value::Null => Ok(String::new()),
            pin => read_skill(pin),
        }
    }
    async fn active(&self, db: &DatabaseTransaction, name: &str) -> Result<(i64, String)> {
        let (rev, id) = store::latest_activation(db, name)
            .await?
            .map(|row| (row.revision, row.proposal))
            .unwrap_or_default();
        let content = if let Some(id) = id {
            read_skill(&self.pin(&proposal(db, &id).await?.digest)?)?
        } else {
            self.baseline(name)?
        };
        Ok((rev, content))
    }
    pub async fn propose(&self, name: &str, content: &str, key: &str) -> Result<String> {
        self.propose_at(name, content, key, None).await
    }
    async fn propose_at(
        &self,
        name: &str,
        content: &str,
        key: &str,
        expected: Option<(i64, String)>,
    ) -> Result<String> {
        ensure!(valid_name(name), "Invalid skill name");
        ensure!(
            valid_content(content),
            "Skill content must contain 1 to 16384 UTF-8 bytes"
        );
        ensure!(!key.is_empty(), "A proposal needs an operation key");
        let id = digest(key);
        let tx = begin_write(&self.db).await?;
        if let Some(old) = store::proposal(&tx, &id).await? {
            ensure!(
                old.name == name && old.content == content,
                "Proposal operation key already has different content"
            );
            return Ok(id);
        }
        let (rev, base) = self.active(&tx, name).await?;
        ensure!(
            expected.is_none_or(|e| e == (rev, digest(&base))),
            "Skill changed during review"
        );
        ensure!(
            content != base,
            "Proposed skill is identical to the active skill"
        );
        store::insert_proposal(&tx, &id, name, content, digest(content), &base, rev).await?;
        tx.commit().await?;
        Ok(id)
    }

    pub async fn consolidate(&self, ids: &[String]) -> Result<String> {
        let ids: Vec<_> = ids
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        ensure!(
            (2..=8).contains(&ids.len()),
            "Select two to eight distinct skill proposals"
        );
        let tx = begin_write(&self.db).await?;
        let mut rows = Vec::new();
        for id in &ids {
            rows.push(proposal(&tx, id).await?)
        }
        let name = &rows[0].name;
        let (rev, base) = self.active(&tx, name).await?;
        for p in &rows {
            require_pending(p)?;
            ensure!(
                p.name == *name && p.base_revision == rev && p.base_content == base,
                "Skill or base revision changed"
            );
            ensure!(
                store::sources(&tx, &p.id).await?.is_empty(),
                "Select original proposals only"
            );
        }
        let draft = digest(&format!(
            r#"["consolidate-v1", [{}]]"#,
            ids.iter()
                .map(|id| json!(id).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if store::proposal(&tx, &draft).await?.is_some() {
            ensure!(
                store::sources(&tx, &draft).await? == ids,
                "Proposal ID conflict"
            );
            require_pending(&proposal(&tx, &draft).await?)?;
            return Ok(draft);
        }
        let content = edits::merge(&base, rows.iter().map(|p| p.content.as_str()))?;
        ensure!(
            valid_content(&content) && content != base,
            "Invalid consolidated skill"
        );
        store::insert_proposal(&tx, &draft, name, &content, digest(&content), &base, rev).await?;
        for id in ids {
            store::insert_source(&tx, &draft, id).await?;
        }
        tx.commit().await?;
        Ok(draft)
    }

    pub async fn list(&self, status: &str) -> Result<Vec<Value>> {
        ensure!(
            matches!(status, "pending" | "approved" | "rejected" | "merged"),
            "Invalid proposal status"
        );
        Ok(store::list_proposals(&self.db, status)
            .await?
            .into_iter()
            .map(|p| json!({"id":p.id,"name":p.name,"digest":p.digest,"base_revision":p.base_revision}))
            .collect())
    }
    pub async fn inspect(&self, id: &str) -> Result<Value> {
        let tx = self.db.begin().await?;
        let p = proposal(&tx, id).await?;
        let sources = store::sources(&tx, id).await?;
        tx.commit().await?;
        Ok(
            json!({"id":id,"name":p.name,"status":p.status,"digest":p.digest,"base_revision":p.base_revision,"content":p.content,"sources":sources,"diff":edits::diff(&p.name,&p.base_content,&p.content)}),
        )
    }
    pub async fn approve(&self, id: &str) -> Result<i64> {
        let tx = begin_write(&self.db).await?;
        let p = proposal(&tx, id).await?;
        require_pending(&p)?;
        for source in store::sources(&tx, id).await? {
            require_pending(&proposal(&tx, &source).await?)?;
        }
        let (rev, active) = self.active(&tx, &p.name).await?;
        ensure!(
            p.base_revision == rev && p.base_content == active,
            "Active skill changed after this proposal was submitted"
        );
        self.publish(&p)?;
        store::update_proposal_status(&tx, id, "approved").await?;
        activate(tx, &p.name, Some(id)).await
    }
    pub async fn reject(&self, id: &str) -> Result<()> {
        let tx = begin_write(&self.db).await?;
        require_pending(&proposal(&tx, id).await?)?;
        store::update_proposal_status(&tx, id, "rejected").await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn history(&self, name: &str) -> Result<Vec<Value>> {
        Ok(store::activation_history(&self.db, name)
            .await?
            .into_iter()
            .map(|a| json!({"revision":a.revision,"proposal":a.proposal}))
            .collect())
    }
    pub async fn rollback(
        &self,
        name: &str,
        id: Option<&str>,
        expected_revision: i64,
    ) -> Result<i64> {
        let tx = begin_write(&self.db).await?;
        let current = store::latest_activation(&tx, name)
            .await?
            .context("Active skill revision changed")?;
        ensure!(
            current.revision == expected_revision,
            "Active skill revision changed"
        );
        ensure!(
            id != current.proposal.as_deref(),
            "Requested version is already active"
        );
        if let Some(id) = id {
            let p = proposal(&tx, id).await?;
            ensure!(
                p.status == "approved" && p.name == name,
                "Rollback requires an approved version of the same skill"
            );
            self.publish(&p)?;
        } else {
            self.baseline(name)?;
        }
        activate(tx, name, id).await
    }
    pub async fn approved_config(&self) -> Result<Value> {
        let mut config = self.config.clone();
        if config.get("skills").is_none() {
            config["skills"] = json!({});
        }
        let skills = config["skills"]
            .as_object_mut()
            .context("Expected skill pins")?;
        for (name, hash) in store::approved_pins(&self.db).await? {
            skills.insert(name, self.pin(&hash)?);
        }
        Ok(config)
    }
}
