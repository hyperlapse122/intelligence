use super::{occurrence, validate};
use crate::{Error, Session, valid_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Ledger {
    pub(super) entries: BTreeMap<String, Series>,
    proposals: BTreeMap<String, Proposal>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Series {
    pub(super) title: String,
    #[serde(default)]
    pub(super) occurrences: Vec<Occurrence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) rule: Option<Rule>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Rule {
    pub(super) start: u64,
    pub(super) end: Option<u64>,
    pub(super) repeat: Repeat,
    pub(super) zone: String,
    #[serde(default)]
    pub(super) states: BTreeMap<usize, State>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Occurrence {
    pub(super) start: u64,
    pub(super) end: Option<u64>,
    pub(super) state: State,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum State {
    Open,
    Completed(u64),
    Cancelled,
}

/// The count includes the occurrence at the requested start time.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Repeat {
    Once,
    Daily(u16),
    Weekly(u16),
    DailyCount(u64),
    WeeklyCount(u64),
    DailyForever,
    WeeklyForever,
}

impl Repeat {
    pub(super) fn parts(self) -> (Option<u64>, i64) {
        match self {
            Self::Once => (Some(1), 0),
            Self::Daily(n) => (Some(n.into()), 1),
            Self::Weekly(n) => (Some(n.into()), 7),
            Self::DailyCount(n) => (Some(n), 1),
            Self::WeeklyCount(n) => (Some(n), 7),
            Self::DailyForever => (None, 1),
            Self::WeeklyForever => (None, 7),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Change {
    /// The proposal ID becomes the series ID. A missing end creates a task.
    Create {
        title: String,
        start: u64,
        end: Option<u64>,
        repeat: Repeat,
        zone: String,
    },
    /// Complete a task occurrence by its zero-based index.
    Complete { series: String, index: usize },
    /// Cancel an occurrence by its zero-based index.
    Cancel { series: String, index: usize },
}

#[derive(Deserialize, Serialize)]
struct Proposal {
    change: Change,
    decision: Decision,
}

#[derive(Deserialize, Serialize)]
enum Decision {
    Pending,
    Approved,
    Rejected,
}

impl Change {
    // Validate on submission and again against the current ledger before approval.
    fn check_or_apply(
        &self,
        entries: &mut BTreeMap<String, Series>,
        id: &str,
        approved_at: Option<u64>,
    ) -> Result<(), Error> {
        match self {
            Self::Create {
                title,
                start,
                end,
                repeat,
                zone,
            } => {
                if title.trim().is_empty() || title.len() > 8192 {
                    return Err(Error::Invalid);
                }
                if entries.contains_key(id) {
                    return Err(Error::Conflict);
                }
                validate(*start, *end, *repeat, zone)?;
                if approved_at.is_some() {
                    entries.insert(
                        id.to_owned(),
                        Series {
                            title: title.clone(),
                            occurrences: Vec::new(),
                            rule: Some(Rule {
                                start: *start,
                                end: *end,
                                repeat: *repeat,
                                zone: zone.clone(),
                                states: BTreeMap::new(),
                            }),
                        },
                    );
                }
            }
            Self::Complete { series, index } | Self::Cancel { series, index } => {
                if !valid_id(series) {
                    return Err(Error::Invalid);
                }
                let entry = entries.get_mut(series).ok_or(Error::Missing)?;
                let complete = matches!(self, Self::Complete { .. });
                if let Some(rule) = &mut entry.rule {
                    let (_, end) =
                        occurrence(rule.start, rule.end, rule.repeat, &rule.zone, *index)
                            .ok_or(Error::Missing)?;
                    if complete && end.is_some() {
                        return Err(Error::Invalid);
                    }
                    if rule.states.contains_key(index) {
                        return Err(Error::Conflict);
                    }
                    if let Some(now) = approved_at {
                        let state = if complete {
                            super::instant(now)?;
                            State::Completed(now)
                        } else {
                            State::Cancelled
                        };
                        rule.states.insert(*index, state);
                    }
                } else {
                    let occurrence = entry.occurrences.get_mut(*index).ok_or(Error::Missing)?;
                    if complete && occurrence.end.is_some() {
                        return Err(Error::Invalid);
                    }
                    if occurrence.state != State::Open {
                        return Err(Error::Conflict);
                    }
                    if let Some(now) = approved_at {
                        occurrence.state = if complete {
                            super::instant(now)?;
                            State::Completed(now)
                        } else {
                            State::Cancelled
                        };
                    }
                }
            }
        }
        Ok(())
    }
}

impl Session<'_> {
    /// Store a personal change for review. Reusing an ID requires the same change.
    pub fn propose_life(&mut self, id: &str, change: Change) -> Result<(), Error> {
        if !valid_id(id) {
            return Err(Error::Invalid);
        }
        let ledger = &mut self.data.life;
        if let Some(proposal) = ledger.proposals.get(id) {
            return if proposal.change == change {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        change.check_or_apply(&mut ledger.entries, id, None)?;
        ledger.proposals.insert(
            id.to_owned(),
            Proposal {
                change,
                decision: Decision::Pending,
            },
        );
        Ok(())
    }

    /// Apply exactly the reviewed change. An approval replay preserves the original outcome.
    pub fn approve_life(&mut self, id: &str, expected: &Change, now: u64) -> Result<(), Error> {
        let ledger = &mut self.data.life;
        let proposal = ledger.proposals.get_mut(id).ok_or(Error::Missing)?;
        if &proposal.change != expected {
            return Err(Error::Conflict);
        }
        match proposal.decision {
            Decision::Approved => return Ok(()),
            Decision::Rejected => return Err(Error::Conflict),
            Decision::Pending => {}
        }
        proposal
            .change
            .check_or_apply(&mut ledger.entries, id, Some(now))?;
        proposal.decision = Decision::Approved;
        Ok(())
    }

    /// Reject a proposal and retain its ID for replays.
    pub fn reject_life(&mut self, id: &str) -> Result<(), Error> {
        let proposal = self.data.life.proposals.get_mut(id).ok_or(Error::Missing)?;
        if matches!(proposal.decision, Decision::Approved) {
            return Err(Error::Conflict);
        }
        proposal.decision = Decision::Rejected;
        Ok(())
    }

    /// List changes awaiting a decision in the authenticated personal space.
    pub fn pending_life(&self) -> impl Iterator<Item = (&str, &Change)> {
        self.data
            .life
            .proposals
            .iter()
            .filter_map(|(id, proposal)| {
                matches!(proposal.decision, Decision::Pending)
                    .then_some((id.as_str(), &proposal.change))
            })
    }
}
