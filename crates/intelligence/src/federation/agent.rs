#![doc = include_str!("../../../../docs/knowledge-agent.md")]
mod answer;
mod graph;
mod suggest;
pub use answer::*;
pub use graph::*;
pub use suggest::*;

use super::{Brain, Data, Error, Hit, Host, Scope, Sources, Teams, valid_id};
use crate::MemorySource;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Citation {
    pub scope: String,
    pub source: Option<String>,
    pub id: String,
    pub version: u64,
    pub locator: Option<String>,
}

impl Citation {
    fn fingerprint(&self) -> String {
        let encoded = serde_json::to_vec(self).expect("string and integer fields");
        let hash = ring::digest::digest(&ring::digest::SHA256, &encoded);
        hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[derive(Serialize)]
struct Document<'a> {
    citation: Citation,
    title: &'a str,
    text: &'a str,
    weight: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Graph,
    Ask,
    Recommend,
    Feedback,
    Memory,
    Resolve,
    Audit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Useful,
    Dismiss,
    Reset,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Proof {
    pub citation: Citation,
    pub field: String,
    pub start: usize,
    pub end: usize,
    pub quote: String,
    pub subject: String,
    pub object: String,
}

#[derive(Debug, Serialize)]
pub struct SourceDocument {
    pub citation: Citation,
    pub title: String,
    pub text: String,
    pub weight: i32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    CorpusPage {
        offset: usize,
        limit: usize,
        #[serde(default)]
        proofs: Vec<Proof>,
        #[serde(default)]
        references: Vec<Citation>,
    },
    Corpus {
        #[serde(default)]
        proofs: Vec<Proof>,
    },
    Graph {
        query: String,
        limit: usize,
    },
    Ask {
        query: String,
        limit: usize,
    },
    Recommend {
        limit: usize,
    },
    Feedback {
        citation: Citation,
        signal: Signal,
    },
    Remember {
        key: String,
        expected: u64,
        value: String,
    },
    Forget {
        key: String,
        expected: u64,
    },
    Resolve {
        citation: Citation,
    },
    Audit {
        after: u64,
    },
}

impl Request {
    pub fn feature(&self) -> Feature {
        match self {
            Self::Graph { .. } | Self::Corpus { .. } | Self::CorpusPage { .. } => Feature::Graph,
            Self::Ask { .. } => Feature::Ask,
            Self::Recommend { .. } => Feature::Recommend,
            Self::Feedback { .. } => Feature::Feedback,
            Self::Remember { .. } | Self::Forget { .. } => Feature::Memory,
            Self::Resolve { .. } => Feature::Resolve,
            Self::Audit { .. } => Feature::Audit,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Corpus(Vec<SourceDocument>),
    CorpusPage {
        stamp: [u8; 32],
        total: usize,
        proof_weights: Vec<i32>,
        documents: Vec<SourceDocument>,
    },
    Graph(Graph),
    Answer(Answer),
    Suggestions(Vec<Suggestion>),
    Feedback,
    Revision(u64),
    Document {
        title: String,
        text: String,
    },
    Audit(Vec<Decision>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decision {
    pub sequence: u64,
    pub at: u64,
    pub feature: Feature,
    pub outcome: String,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct State(BTreeMap<String, Profile>);
impl State {
    pub(crate) fn empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Profile {
    feedback: BTreeMap<String, Signal>,
    decisions: VecDeque<Decision>,
}

impl Profile {
    fn record(&mut self, feature: Feature, result: &Result<Response, Error>) {
        let sequence = self
            .decisions
            .back()
            .map_or(1, |d| d.sequence.saturating_add(1));
        if self.decisions.len() >= 512 {
            self.decisions.pop_front();
        }
        let outcome = match result {
            Ok(_) => "allowed",
            Err(Error::Unauthorized) => "denied",
            Err(Error::Conflict) => "conflict",
            Err(Error::Missing) => "missing",
            Err(_) => "invalid",
        };
        self.decisions.push_back(Decision {
            sequence,
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            feature,
            outcome: outcome.into(),
        });
    }
}

pub struct Agent<'a> {
    person: &'a str,
    data: &'a mut Data,
    teams: &'a mut Teams,
    scope: Scope<'a>,
    namespace: String,
    denied: BTreeSet<Feature>,
}

impl Host {
    /// Construct one agent per authenticated request, using operator-owned denials.
    pub fn agent<'a>(
        &'a mut self,
        authorization: &str,
        teams: &'a mut Teams,
        scope: Scope<'a>,
        denied: &[Feature],
    ) -> Result<Agent<'a>, Error> {
        let person = self
            .directory
            .authenticate(authorization)
            .ok_or(Error::Unauthorized)?
            .id();
        let namespace = match scope {
            Scope::Personal => format!("person:{person}"),
            Scope::Team(team) if valid_id(team) => format!("team:{team}"),
            _ => return Err(Error::Invalid),
        };
        Ok(Agent {
            person,
            data: self.spaces.entry(person.into()).or_default(),
            teams,
            scope,
            namespace,
            denied: denied.iter().copied().collect(),
        })
    }
}

impl Agent<'_> {
    pub fn run(&mut self, sources: &Sources, request: Request) -> Result<Response, Error> {
        let feature = request.feature();
        let result = self.evaluate(sources, request);
        self.data
            .knowledge
            .0
            .entry(self.namespace.clone())
            .or_default()
            .record(feature, &result);
        result
    }

    fn evaluate(&mut self, sources: &Sources, request: Request) -> Result<Response, Error> {
        if self.denied.contains(&request.feature())
            || (matches!(request, Request::Corpus { .. } | Request::CorpusPage { .. })
                && self.denied.contains(&Feature::Resolve))
        {
            return Err(Error::Unauthorized);
        }
        if let Scope::Team(team) = self.scope {
            self.teams
                .grants
                .role(team, self.person)
                .ok_or(Error::Unauthorized)?;
        }
        match &request {
            Request::Remember {
                key,
                expected,
                value,
            } => return self.write(key, *expected, Some(value)),
            Request::Forget { key, expected } => return self.write(key, *expected, None),
            Request::Audit { after } => {
                let history = self
                    .data
                    .knowledge
                    .0
                    .get(&self.namespace)
                    .into_iter()
                    .flat_map(|p| p.decisions.iter())
                    .filter(|d| d.sequence > *after)
                    .cloned()
                    .collect();
                return Ok(Response::Audit(history));
            }
            Request::Ask { query, .. } if query.trim().is_empty() => return Err(Error::Invalid),
            Request::Graph { query, limit } | Request::Ask { query, limit }
                if query.len() > 4096 || !(1..=64).contains(limit) =>
            {
                return Err(Error::Invalid);
            }
            Request::Recommend { limit } if !(1..=64).contains(limit) => {
                return Err(Error::Invalid);
            }
            _ => {}
        }
        let brain = Brain {
            person: self.person,
            personal: matches!(self.scope, Scope::Personal).then_some(&*self.data),
            teams: self.teams,
        };
        let hits = match &request {
            Request::Graph { query, limit } if !query.trim().is_empty() => brain
                .retrieve(sources, &[self.scope], query, *limit, None)?
                .into_iter()
                .map(|r| r.hit)
                .collect(),
            Request::Graph { limit, .. } => {
                brain.search_selected(Some(sources), &[self.scope], "", *limit)?
            }
            _ => brain.search_selected(Some(sources), &[self.scope], "", usize::MAX)?,
        };
        let profile = self
            .data
            .knowledge
            .0
            .get(&self.namespace)
            .filter(|_| !self.denied.contains(&Feature::Feedback));
        let docs: Vec<_> = hits
            .into_iter()
            .map(|hit| {
                let (source, id, version, locator, title, text) = match hit {
                    Hit::Imported {
                        source,
                        generation,
                        item,
                        ..
                    } => (
                        Some(source.into()),
                        item.id.clone(),
                        generation,
                        Some(item.citation.clone()),
                        item.title.as_str(),
                        item.text.as_str(),
                    ),
                    Hit::Personal(note) => (
                        None,
                        note.key.into(),
                        note.revision,
                        None,
                        note.key,
                        note.value,
                    ),
                    Hit::Team {
                        key,
                        value,
                        revision,
                        ..
                    } => (None, key.into(), revision, None, key, value),
                };
                let citation = Citation {
                    scope: self.namespace.clone(),
                    source,
                    id,
                    version,
                    locator,
                };
                let weight = match profile
                    .filter(|p| !p.feedback.is_empty())
                    .and_then(|p| p.feedback.get(&citation.fingerprint()))
                {
                    Some(Signal::Useful) => 1,
                    Some(Signal::Dismiss) => -1,
                    _ => 0,
                };
                Document {
                    citation,
                    title,
                    text,
                    weight,
                }
            })
            .collect();
        let mut update = None;
        let window = match &request {
            Request::CorpusPage { offset, limit, .. } if *limit <= 200 => Some((*offset, *limit)),
            Request::CorpusPage { .. } => return Err(Error::Invalid),
            _ => None,
        };
        if let Request::CorpusPage { references, .. } = &request
            && !references.is_empty()
        {
            let available: std::collections::BTreeSet<_> =
                docs.iter().map(|doc| &doc.citation).collect();
            if references.iter().any(|c| !available.contains(c)) {
                return Err(Error::Missing);
            }
        }
        let response = match request {
            Request::Corpus { proofs } | Request::CorpusPage { proofs, .. } => {
                let mut proof_weights = Vec::with_capacity(proofs.len());
                let index: BTreeMap<_, _> = if proofs.is_empty() {
                    BTreeMap::new()
                } else {
                    docs.iter().map(|d| (&d.citation, d)).collect()
                };
                for proof in proofs {
                    let doc = index.get(&proof.citation).ok_or(Error::Missing)?;
                    proof_weights.push(doc.weight);
                    let field = match proof.field.as_str() {
                        "title" => doc.title,
                        "text" => doc.text,
                        _ => return Err(Error::Invalid),
                    };
                    if proof.subject.trim().is_empty()
                        || proof.object.trim().is_empty()
                        || field.get(proof.start..proof.end) != Some(proof.quote.as_str())
                        || !proof
                            .quote
                            .to_lowercase()
                            .contains(&proof.subject.to_lowercase())
                        || !proof
                            .quote
                            .to_lowercase()
                            .contains(&proof.object.to_lowercase())
                    {
                        return Err(Error::Invalid);
                    }
                }
                let owned = |doc: &Document<'_>| SourceDocument {
                    citation: doc.citation.clone(),
                    title: doc.title.into(),
                    text: doc.text.into(),
                    weight: doc.weight,
                };
                if let Some((offset, limit)) = window {
                    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
                    for doc in &docs {
                        let encoded = serde_json::to_vec(doc).map_err(|_| Error::Invalid)?;
                        hash.update(&(encoded.len() as u64).to_be_bytes());
                        hash.update(&encoded);
                    }
                    Response::CorpusPage {
                        stamp: hash
                            .finish()
                            .as_ref()
                            .try_into()
                            .map_err(|_| Error::Invalid)?,
                        total: docs.len(),
                        proof_weights,
                        documents: docs.iter().skip(offset).take(limit).map(owned).collect(),
                    }
                } else {
                    Response::Corpus(docs.iter().map(owned).collect())
                }
            }
            Request::Graph { .. } => Response::Graph(graph::build(&docs)),
            Request::Ask { query, limit } => Response::Answer(answer::answer(&docs, &query, limit)),
            Request::Recommend { limit } => Response::Suggestions(suggest::suggest(&docs, limit)),
            Request::Resolve { citation } => {
                let d = docs
                    .iter()
                    .find(|d| d.citation == citation)
                    .ok_or(Error::Missing)?;
                Response::Document {
                    title: d.title.into(),
                    text: d.text.into(),
                }
            }
            Request::Feedback { citation, signal } => {
                if !docs.iter().any(|d| d.citation == citation) {
                    return Err(Error::Missing);
                }
                update = Some((citation.fingerprint(), signal));
                Response::Feedback
            }
            _ => unreachable!(),
        };
        if docs
            .iter()
            .filter_map(|d| d.citation.source.as_deref())
            .any(|id| !sources.lease_valid(id))
        {
            return Err(Error::Missing);
        }
        if let Some((key, signal)) = update {
            let profile = self
                .data
                .knowledge
                .0
                .entry(self.namespace.clone())
                .or_default();
            if signal == Signal::Reset {
                profile.feedback.remove(&key);
            } else {
                profile.feedback.insert(key, signal);
            }
        }
        Ok(response)
    }

    fn write(
        &mut self,
        key: &str,
        expected: u64,
        value: Option<&String>,
    ) -> Result<Response, Error> {
        let revision = match self.scope {
            Scope::Personal => {
                if self.data.revision(key) != expected {
                    return Err(Error::Conflict);
                }
                if value.is_none() && !self.data.memory.contains_key(key) {
                    return Err(Error::Missing);
                }
                self.data
                    .update(key, value.map(String::as_str), MemorySource::User)?;
                self.data.revision(key)
            }
            Scope::Team(team) => {
                let value = value.ok_or(Error::Invalid)?;
                Brain {
                    person: self.person,
                    personal: None,
                    teams: self.teams,
                }
                .put_team(team, key, expected, value)?
            }
        };
        Ok(Response::Revision(revision))
    }
}
