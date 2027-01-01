//! Persist goal terms and verified completion independently of model claims.
use intelligence_database::{
    orm::{DatabaseConnection, TransactionTrait},
    sqlite_connection,
    storage::{begin_write, goals as repository},
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub enum Criterion {
    Answer { answer: String },
    File { path: String, sha256: String },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Terms {
    pub owner: Vec<serde_json::Value>,
    pub objective: String,
    pub criteria: BTreeMap<String, Criterion>,
    pub attempts: u8,
    pub files: Option<String>,
}
pub struct Goals {
    db: DatabaseConnection,
    allowed_paths: std::collections::BTreeSet<String>,
}
impl Goals {
    pub async fn new(
        pool: SqlitePool,
        allowed_paths: impl IntoIterator<Item = String>,
    ) -> Result<Self, sqlx::Error> {
        intelligence_database::sqlite(&pool).await?;
        Ok(Self {
            db: sqlite_connection(&pool),
            allowed_paths: allowed_paths.into_iter().collect(),
        })
    }
    pub async fn create(
        &self,
        id: &str,
        terms: &Terms,
        cap: i64,
    ) -> Result<(), Box<dyn std::error::Error>> {
        fn valid(s: &str, max: usize) -> bool {
            !s.is_empty()
                && s.len() <= max
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        }
        if !valid(id, 64)
            || terms.objective.trim().is_empty()
            || terms.objective.len() > 8000
            || !(1..=10).contains(&terms.attempts)
            || terms.criteria.is_empty()
            || terms.criteria.len() > 16
            || cap <= 0
            || cap > 1_000_000_000_000
        {
            return Err("Invalid goal or limits".into());
        }
        for (name, rule) in &terms.criteria {
            if !valid(name, 48) {
                return Err("Invalid criterion".into());
            }
            match rule {
                Criterion::Answer { answer } if answer.trim().is_empty() => {
                    return Err("Invalid answer".into());
                }
                Criterion::File { path, sha256 }
                    if path.is_empty()
                        || sha256.len() != 64
                        || !sha256
                            .bytes()
                            .all(|x| x.is_ascii_digit() || (b'a'..=b'f').contains(&x))
                        || terms
                            .files
                            .as_ref()
                            .is_none_or(|p| !std::path::Path::new(p).is_absolute())
                        || !self.allowed_paths.contains(path) =>
                {
                    return Err("Invalid file criterion".into());
                }
                _ => (),
            }
        }
        let encoded = serde_json::to_string(terms)?;
        if serde_json::to_vec(&terms.criteria)?.len() > 4096 {
            return Err("Criteria too large".into());
        }
        let tx = self.db.begin().await?;
        repository::insert(&tx, id, encoded, cap).await?;
        let row = repository::get(&tx, id).await?;
        let existing: Terms = serde_json::from_str(&row.terms)?;
        if existing != *terms || row.cap != cap {
            return Err("Goal ID already has different terms".into());
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn cancel(
        &self,
        id: &str,
        owner: &[serde_json::Value],
    ) -> Result<(), Box<dyn std::error::Error>> {
        let tx = begin_write(&self.db).await?;
        let terms = repository::get(&tx, id).await?.terms;
        if serde_json::from_str::<Terms>(&terms)?.owner != owner {
            return Err("Goal owner changed".into());
        }
        repository::cancel(&tx, id).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// Results supplied by independent criteria checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
}
impl Goals {
    /// Complete an already persisted attempt using independently checked outcomes.
    async fn finish(
        &self,
        id: &str,
        owner: &[serde_json::Value],
        attempt: i64,
        checks: &BTreeMap<String, Check>,
        call_ceiling: i64,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let tx = begin_write(&self.db).await?;
        let row = repository::get(&tx, id).await?;
        let terms: Terms = serde_json::from_str(&row.terms)?;
        if terms.owner != owner {
            return Err("Goal owner changed".into());
        }
        if row.state != "active" || row.attempt != attempt {
            return Err("Goal stopped or attempt changed".into());
        }
        if checks.len() != terms.criteria.len()
            || terms.criteria.keys().any(|k| !checks.contains_key(k))
        {
            return Err("Missing criterion check".into());
        }
        if call_ceiling <= 0 {
            return Err("Invalid call ceiling".into());
        }
        let spent = repository::spent(&tx, id).await?;
        let cap = row.cap;
        let state = if checks.values().all(|v| v.passed) {
            "verified"
        } else if attempt < i64::from(terms.attempts) && spent.saturating_add(call_ceiling) <= cap {
            "ready"
        } else {
            "exhausted"
        };
        if !repository::finish_attempt(&tx, id, attempt, serde_json::to_string(checks)?, state)
            .await?
        {
            return Err("Attempt missing or already settled".into());
        }
        tx.commit().await?;
        Ok(state.into())
    }
}

#[derive(Debug)]
pub struct Attempt {
    pub number: i64,
    pub run: String,
    pub prompt: String,
}
fn encoded(value: &impl Serialize) -> Result<String, serde_json::Error> {
    let raw = serde_json::to_string(value)?;
    let mut out = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in raw.chars() {
        out.push(c);
        if quoted {
            if escaped {
                escaped = false
            } else if c == '\\' {
                escaped = true
            } else if c == '"' {
                quoted = false
            }
        } else if c == '"' {
            quoted = true
        } else if c == ',' || c == ':' {
            out.push(' ')
        }
    }
    Ok(out)
}
impl Goals {
    /// Claim the next goal attempt. The caller must hold a process-safe goal lock.
    async fn prepare(
        &self,
        id: &str,
        owner: &[serde_json::Value],
        ceiling: i64,
    ) -> Result<Option<Attempt>, Box<dyn std::error::Error>> {
        use sha2::{Digest, Sha256};
        if ceiling <= 0 {
            return Err("Invalid ceiling".into());
        }
        let tx = begin_write(&self.db).await?;
        let row = repository::get(&tx, id).await?;
        let terms: Terms = serde_json::from_str(&row.terms)?;
        if terms.owner != owner {
            return Err("Goal owner changed".into());
        }
        let state = row.state;
        let mut number = row.attempt;
        let cap = row.cap;
        let result = if state == "ready" {
            let spent = repository::spent(&tx, id).await?;
            if spent.saturating_add(ceiling) > cap {
                repository::exhaust(&tx, id).await?;
                None
            } else {
                number += 1;
                let run = hex::encode(Sha256::digest(
                    encoded(&serde_json::json!(["goal-v1", owner, id, number]))?.as_bytes(),
                ));
                let criteria: BTreeMap<&str, serde_json::Value> = terms
                    .criteria
                    .iter()
                    .map(|(name, rule)| {
                        (
                            name.as_str(),
                            match rule {
                                Criterion::Answer { .. } => serde_json::json!("answer"),
                                Criterion::File { path, .. } => serde_json::json!({"path":path}),
                            },
                        )
                    })
                    .collect();
                let mut prompt = format!(
                    "{}\nAcceptance criteria:\n{}",
                    terms.objective,
                    encoded(&criteria)?
                );
                if number > 1 {
                    let previous = repository::attempt(&tx, id, number - 1).await?.checks;
                    prompt.push_str("\nPrevious check results:\n");
                    prompt.push_str(&previous.ok_or("Previous checks missing")?);
                }
                repository::start_attempt(&tx, id, number, &run, &prompt).await?;
                Some(Attempt {
                    number,
                    run,
                    prompt,
                })
            }
        } else if state == "active" {
            let row = repository::attempt(&tx, id, number).await?;
            Some(Attempt {
                number,
                run: row.run,
                prompt: row.prompt,
            })
        } else {
            None
        };
        tx.commit().await?;
        Ok(result)
    }
}

impl Goals {
    /// Evaluate the operator-pinned criteria. File values are read from the allowlisted store.
    pub async fn evaluate(
        &self,
        terms: &Terms,
        answer: &str,
        files: Option<&crate::files::Files>,
    ) -> Result<BTreeMap<String, Check>, Box<dyn std::error::Error>> {
        use sha2::{Digest, Sha256};
        let mut checks = BTreeMap::new();
        for (name, criterion) in &terms.criteria {
            let check = match criterion {
                Criterion::Answer { answer: expected } => Check {
                    passed: answer == expected,
                    revision: None,
                },
                Criterion::File { path, sha256 } => {
                    if !self.allowed_paths.contains(path) {
                        return Err("File grant revoked".into());
                    }
                    let entry = files.ok_or("File store missing")?.read(path).await?;
                    Check {
                        passed: entry.value.as_ref().is_some_and(|value| {
                            hex::encode(Sha256::digest(value.as_bytes())) == *sha256
                        }),
                        revision: Some(entry.revision),
                    }
                }
            };
            checks.insert(name.clone(), check);
        }
        Ok(checks)
    }
}
/// Hold this claim across model calls. The OS releases the lock if a worker dies.
pub struct GoalClaim<'a> {
    goals: &'a Goals,
    id: String,
    _file: std::fs::File,
}
impl Goals {
    pub fn claim<'a>(
        &'a self,
        workspace_path: &std::path::Path,
        id: &str,
    ) -> Result<GoalClaim<'a>, Box<dyn std::error::Error>> {
        use sha2::{Digest, Sha256};
        let mut path = workspace_path.as_os_str().to_os_string();
        path.push(format!(
            ".{}.lock",
            hex::encode(Sha256::digest(id.as_bytes()))
        ));
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(std::path::PathBuf::from(path))?;
        file.try_lock().map_err(|_| "Goal already running")?;
        Ok(GoalClaim {
            goals: self,
            id: id.to_owned(),
            _file: file,
        })
    }
}
impl GoalClaim<'_> {
    pub async fn prepare(
        &self,
        owner: &[serde_json::Value],
        ceiling: i64,
    ) -> Result<Option<Attempt>, Box<dyn std::error::Error>> {
        self.goals.prepare(&self.id, owner, ceiling).await
    }
    pub async fn finish(
        &self,
        owner: &[serde_json::Value],
        attempt: i64,
        checks: &BTreeMap<String, Check>,
        ceiling: i64,
    ) -> Result<String, Box<dyn std::error::Error>> {
        self.goals
            .finish(&self.id, owner, attempt, checks, ceiling)
            .await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;
    #[tokio::test]
    async fn goal_replay_owner_and_budget() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let goals = Goals::new(pool.clone(), std::iter::empty()).await.unwrap();
        let terms = Terms {
            owner: vec![serde_json::json!("alice")],
            objective: "objective".into(),
            criteria: BTreeMap::from([(
                "proof".into(),
                Criterion::Answer {
                    answer: "yes".into(),
                },
            )]),
            attempts: 3,
            files: None,
        };
        let path = std::env::temp_dir().join(format!("goal-lock-{}", std::process::id()));
        let claim = goals.claim(&path, "goal").unwrap();
        assert!(goals.claim(&path, "goal").is_err());
        drop(claim);
        assert!(goals.claim(&path, "goal").is_ok());
        let lock = std::path::PathBuf::from(format!(
            "{}.{}.lock",
            path.display(),
            hex::encode(sha2::Sha256::digest(b"goal"))
        ));
        std::fs::remove_file(lock).unwrap();
        goals.create("goal", &terms, 100).await.unwrap();
        goals.create("goal", &terms, 100).await.unwrap();
        assert!(goals.create("goal", &terms, 101).await.is_err());
        assert!(
            goals
                .cancel("goal", &[serde_json::json!("bob")])
                .await
                .is_err()
        );
        let attempt = goals
            .prepare("goal", &terms.owner, 50)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(attempt.number, 1);
        assert_eq!(
            attempt.run,
            "03af6a170e780c9eac4e22e56d0635b59fc2ed3dc4d8e78cb9a9165b3d4af8b7"
        );
        assert!(!attempt.prompt.contains("yes"));
        assert_eq!(
            goals
                .prepare("goal", &terms.owner, 50)
                .await
                .unwrap()
                .unwrap()
                .run,
            attempt.run
        );
        let checks = BTreeMap::from([(
            "proof".into(),
            Check {
                passed: false,
                revision: None,
            },
        )]);
        // The first charge was settled below its reservation. Include an open
        // reservation and a charge from another run to check goal scoping.
        for (run, version, reserved, actual) in [
            (attempt.run.as_str(), 1, 90, Some(30)),
            (attempt.run.as_str(), 2, 20, None),
            ("unrelated", 1, 100, None),
        ] {
            sqlx::query("INSERT INTO charges (run, version, reserved, actual) VALUES (?, ?, ?, ?)")
                .bind(run)
                .bind(version)
                .bind(reserved)
                .bind(actual)
                .execute(&pool)
                .await
                .unwrap();
        }
        assert_eq!(
            goals
                .finish("goal", &terms.owner, 1, &checks, 50)
                .await
                .unwrap(),
            "ready"
        );
        let next = goals
            .prepare("goal", &terms.owner, 50)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(next.number, 2);
        assert!(next.prompt.contains("Previous check results"));
        assert_eq!(
            goals
                .finish("goal", &terms.owner, 2, &checks, 51)
                .await
                .unwrap(),
            "exhausted"
        );
        goals.create("cancel", &terms, 100).await.unwrap();
        assert!(
            goals
                .prepare("cancel", &terms.owner, 50)
                .await
                .unwrap()
                .is_some()
        );
        goals.cancel("cancel", &terms.owner).await.unwrap();
        let state: String = sqlx::query_scalar("SELECT state FROM goals WHERE id='cancel'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "cancelled");
    }
}
