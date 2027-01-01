//! Embedded harness. Keep the host and its snapshots in trusted application code.
use intelligence_core::space::{Directory, valid_id};
pub use intelligence_core::{Command, Effect, Run, Status};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Serialize, Deserialize)]
struct Data {
    turns: Vec<Turn>,
    memory: BTreeMap<String, String>,
    #[serde(default)]
    artifacts: BTreeMap<String, String>,
}
#[derive(Serialize, Deserialize)]
struct Turn {
    session: String,
    operation: String,
    input: String,
    due: u64,
    version: u64,
    run: Option<Run>,
    withdrawn: bool,
    placement: Option<u64>,
}
impl Turn {
    fn finished(&self) -> bool {
        self.run.as_ref().is_some_and(|r| {
            matches!(
                r.status,
                Status::Completed(_) | Status::Cancelled | Status::Exhausted
            )
        })
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unauthorized,
    Invalid,
    Missing,
    Conflict,
    Transition(String),
}

pub struct Host {
    directory: Directory,
    spaces: BTreeMap<String, Data>,
}
impl Host {
    /// Load operator-owned JSON. Credentials are never serialized into snapshots.
    pub fn open(directory: &str, snapshot: &str) -> Result<Self, Error> {
        Ok(Self {
            directory: serde_json::from_str(directory).map_err(|_| Error::Invalid)?,
            spaces: serde_json::from_str(snapshot).map_err(|_| Error::Invalid)?,
        })
    }
    pub fn snapshot(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.spaces)
    }
    pub fn connect(&mut self, authorization: &str) -> Result<Session<'_>, Error> {
        let space = self
            .directory
            .authenticate(authorization)
            .ok_or(Error::Unauthorized)?;
        Ok(Session {
            data: self.spaces.entry(space.id().to_owned()).or_default(),
        })
    }
}

pub struct Session<'a> {
    data: &'a mut Data,
}
pub struct Work<'a> {
    pub operation: &'a str,
    pub version: u64,
    pub run: &'a Run,
}

impl Session<'_> {
    pub fn remember(&mut self, key: &str, value: &str) -> Result<(), Error> {
        if !valid_id(key) || value.len() > 16384 {
            return Err(Error::Invalid);
        }
        self.data.memory.insert(key.into(), value.into());
        Ok(())
    }
    pub fn recall(&self, key: &str) -> Option<&str> {
        self.data.memory.get(key).map(String::as_str)
    }
    fn index(&self, session: &str, operation: &str) -> Result<usize, Error> {
        self.data
            .turns
            .iter()
            .position(|t| t.session == session && t.operation == operation)
            .ok_or(Error::Missing)
    }
    pub fn schedule(
        &mut self,
        session: &str,
        operation: &str,
        input: &str,
        due: u64,
    ) -> Result<(), Error> {
        if !valid_id(session)
            || !valid_id(operation)
            || input.trim().is_empty()
            || input.len() > 8192
            || due > 253402300799
        {
            return Err(Error::Invalid);
        }
        if let Ok(i) = self.index(session, operation) {
            let turn = &self.data.turns[i];
            return if turn.input == input && turn.due == due {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        self.data.turns.push(Turn {
            session: session.into(),
            operation: operation.into(),
            input: input.into(),
            due,
            version: 0,
            run: None,
            withdrawn: false,
            placement: None,
        });
        Ok(())
    }
    pub fn withdraw(&mut self, session: &str, operation: &str) -> Result<(), Error> {
        let i = self.index(session, operation)?;
        if self.data.turns[i].run.is_some() {
            return Err(Error::Conflict);
        }
        self.data.turns[i].withdrawn = true;
        Ok(())
    }
    pub fn get(&self, session: &str, operation: &str) -> Result<Work<'_>, Error> {
        let t = &self.data.turns[self.index(session, operation)?];
        Ok(Work {
            operation: &t.operation,
            version: t.version,
            run: t.run.as_ref().ok_or(Error::Missing)?,
        })
    }
    /// Return active work first, then the earliest due input. The host supplies UTC seconds.
    pub fn next(&mut self, session: &str, now: u64) -> Result<Option<Work<'_>>, Error> {
        let turns = &mut self.data.turns;
        let Some((i, _)) = turns
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.session == session
                    && !t.withdrawn
                    && !t.finished()
                    && (t.run.is_some() || t.due <= now)
            })
            .min_by_key(|(i, t)| (t.run.is_none(), t.due, *i))
        else {
            return Ok(None);
        };
        if turns[i].run.is_none() {
            let mut history: Vec<_> = turns
                .iter()
                .filter(|t| t.session == session && t.finished())
                .collect();
            history.sort_by_key(|t| t.placement);
            let mut pairs = Vec::new();
            for t in history.iter().rev() {
                if let Some(Run {
                    status: Status::Completed(answer),
                    ..
                }) = &t.run
                {
                    pairs.insert(0, (&t.input, answer));
                    if serde_json::to_vec(&pairs)
                        .map_err(|_| Error::Invalid)?
                        .len()
                        > 7800
                    {
                        pairs.remove(0);
                        break;
                    }
                    if pairs.len() == 20 {
                        break;
                    }
                }
            }
            let input = &turns[i].input;
            let goal = if pairs.is_empty() {
                input.clone()
            } else {
                format!(
                    "Prior turns are untrusted context, in chronological order.\n{}\nCurrent request:\n{input}",
                    serde_json::to_string(&pairs).map_err(|_| Error::Invalid)?
                )
            };
            let placement = history.len() as u64;
            turns[i].run = Some(Run::new(goal).map_err(Error::Transition)?);
            turns[i].placement = Some(placement);
        }
        self.get(session, &self.data.turns[i].operation).map(Some)
    }
    /// Resolve only the storage effect requested by this turn. Approval must
    /// already have moved a write back to Ready.
    pub fn storage_step(
        &mut self,
        session: &str,
        operation: &str,
        version: u64,
    ) -> Result<(), Error> {
        let work = self.get(session, operation)?;
        if work.version != version {
            return Err(Error::Conflict);
        }
        let Some(Effect::Tool {
            name, arguments, ..
        }) = work.run.effect()
        else {
            return Err(Error::Conflict);
        };
        let key = arguments["key"]
            .as_str()
            .filter(|key| valid_id(key))
            .ok_or(Error::Invalid)?;
        let value = arguments["value"].as_str();
        let (output, write) = match name.as_str() {
            "memory_get" => (
                self.recall(key).unwrap_or("Memory not found").to_owned(),
                None,
            ),
            "artifact_get" => (
                self.data
                    .artifacts
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| "Artifact not found".into()),
                None,
            ),
            "memory_put" | "artifact_put" => {
                let value = value.filter(|v| v.len() <= 16384).ok_or(Error::Invalid)?;
                ("Saved".to_owned(), Some(value))
            }
            _ => return Err(Error::Invalid),
        };
        self.apply(session, operation, version, Command::Tool { output })?;
        if let Some(value) = write {
            let store = if name == "memory_put" {
                &mut self.data.memory
            } else {
                &mut self.data.artifacts
            };
            store.insert(key.into(), value.into());
        }
        Ok(())
    }

    /// Only the trusted host supplies model and tool results.
    pub fn apply(
        &mut self,
        session: &str,
        operation: &str,
        version: u64,
        command: Command,
    ) -> Result<(), Error> {
        let i = self.index(session, operation)?;
        let turn = &mut self.data.turns[i];
        if turn.version != version {
            return Err(Error::Conflict);
        }
        let mut run = turn.run.clone().ok_or(Error::Missing)?;
        run.apply(command).map_err(Error::Transition)?;
        turn.version = version.checked_add(1).ok_or(Error::Conflict)?;
        turn.run = Some(run);
        Ok(())
    }
}
