//! Three-way merge of a draft that two people or devices changed from the same base.
//!
//! Changes on different lines are merged and listed. When both changed the same line, one moved
//! what the other changed, or both changed the order and only one order can hold, a person
//! decides. Nothing here looks at meaning: two lines that contradict each other merge, and the
//! list of changes is what shows it.
//!
//! A line that is gone in one place and a new line in another can be one line that was moved and
//! reworded, and no rule about words can tell for sure. So what happens depends on what a wrong
//! guess would cost:
//! - In a place that became a choice, a side took a line away without a replacement there, and
//!   added a new line elsewhere. An answer about that place alone could keep both versions of the
//!   line, so the person chooses between the two complete drafts. A side that replaced its lines in
//!   that place keeps the choice about them.
//! - Both sides took the line away, and one of them added a new line elsewhere. Nothing is lost
//!   when they merge, and the list shows it. Two people who tick off the same item must not be
//!   asked each time. Only a new line that looks like the old one asks.
//!
//! A line can be in a draft more than once. Whatever the answers are, the result has it at most as
//! often as the draft that has it most, and at least as often as the draft that has it least. When
//! one side kept the number of the base, the result has the number of the other side. Places that
//! could break this together become one choice, and then the line is there as often as in the draft
//! of the chosen side. This holds for every line that is more than white space. Blank lines move
//! freely.

mod diff;
mod ending;
mod line;
mod sentence;

use crate::text::{MAX_DRAFT, fits};
use orbit_types::{Pick, Resolution};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Mine,
    Theirs,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Inserted,
    Deleted,
    Edited,
}

/// One change that was made without asking. Undoing every notice of a merge gives the base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub origin: Origin,
    pub change: Change,
    /// First line of the change in the merged text, or in its segment while choices are open. A
    /// deletion has no lines and names the line that now stands in its place.
    pub line: usize,
    pub lines: usize,
    pub before: String,
    pub after: String,
}

/// A line that ends with a carriage return and a line feed keeps the carriage return here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Segment {
    Agreed {
        lines: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notices: Vec<Notice>,
    },
    Choice {
        base: Vec<String>,
        mine: Vec<String>,
        theirs: Vec<String>,
        /// Both changes in one line, when they are in different sentences. Only a proposal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combined: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merged {
    pub text: String,
    /// Empty when only one side changed the draft, or both wrote the same text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Merge {
    Merged(Merged),
    Conflicted(Conflict),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeError {
    /// A draft is longer than [`MAX_DRAFT`].
    TooLong,
    /// The number of picks is not the number of choices.
    PickCount,
    /// The choice offers no combined line.
    NothingCombined,
}

/// Swapping `mine` and `theirs` gives the same text and the same choices.
pub fn merge(base: &str, mine: &str, theirs: &str) -> Result<Merge, MergeError> {
    if ![base, mine, theirs]
        .iter()
        .all(|text| fits(text, MAX_DRAFT))
    {
        return Err(MergeError::TooLong);
    }
    let unmerged = |text: &str| {
        Ok(Merge::Merged(Merged {
            text: text.to_owned(),
            notices: Vec::new(),
        }))
    };
    if mine == theirs || theirs == base {
        return unmerged(mine);
    }
    if mine == base {
        return unmerged(theirs);
    }
    let Some(segments) = line::merge(&ending::split_all([base, mine, theirs])) else {
        return Ok(Merge::Conflicted(Conflict::whole(base, mine, theirs)));
    };
    let conflict = Conflict { segments };
    if conflict.choices() > 0 {
        return Ok(Merge::Conflicted(conflict));
    }
    Ok(match conflict.pick(&[]) {
        Ok(merged) => Merge::Merged(merged),
        // Each draft fits and both changes together do not, so only one of them can stay whole.
        Err(_) => Merge::Conflicted(Conflict::whole(base, mine, theirs)),
    })
}

/// The draft that a person's decision gives. `mine` and `theirs` are the merged drafts. A merge
/// without a `conflict` can still be decided with a complete version.
pub fn resolve(
    conflict: Option<&Conflict>,
    mine: &str,
    theirs: &str,
    resolution: &Resolution,
) -> Result<Merged, MergeError> {
    let whole = |text: &str| {
        if fits(text, MAX_DRAFT) {
            Ok(Merged {
                text: text.to_owned(),
                notices: Vec::new(),
            })
        } else {
            Err(MergeError::TooLong)
        }
    };
    match resolution {
        Resolution::Mine => whole(mine),
        Resolution::Theirs => whole(theirs),
        Resolution::Text(text) => whole(text),
        Resolution::Picks(picks) => conflict.ok_or(MergeError::PickCount)?.pick(picks),
    }
}

impl Conflict {
    /// One choice between the two complete versions.
    pub fn whole(base: &str, mine: &str, theirs: &str) -> Self {
        let [base, mine, theirs] = [base, mine, theirs].map(|draft| {
            let lines = ending::split(draft).into_iter();
            lines.map(|line| line.as_written([None; 3])).collect()
        });
        Self {
            segments: vec![Segment::Choice {
                base,
                mine,
                theirs,
                combined: None,
            }],
        }
    }

    fn choices(&self) -> usize {
        self.segments
            .iter()
            .filter(|segment| matches!(segment, Segment::Choice { .. }))
            .count()
    }

    fn pick(&self, picks: &[Pick]) -> Result<Merged, MergeError> {
        if picks.len() != self.choices() {
            return Err(MergeError::PickCount);
        }
        let mut picks = picks.iter();
        let mut out: Vec<String> = Vec::new();
        let mut all_notices = Vec::new();
        for segment in &self.segments {
            match segment {
                Segment::Agreed { lines, notices } => {
                    all_notices.extend(notices.iter().map(|notice| Notice {
                        line: notice.line + out.len(),
                        ..notice.clone()
                    }));
                    out.extend_from_slice(lines);
                }
                Segment::Choice {
                    mine,
                    theirs,
                    combined,
                    ..
                } => match picks.next().ok_or(MergeError::PickCount)? {
                    Pick::Mine => out.extend_from_slice(mine),
                    Pick::Theirs => out.extend_from_slice(theirs),
                    Pick::Combined => {
                        out.push(combined.clone().ok_or(MergeError::NothingCombined)?)
                    }
                    Pick::Text(text) if text.is_empty() => {}
                    Pick::Text(text) => {
                        out.extend(ending::split_like(text, mine.first().or(theirs.first())))
                    }
                },
            }
        }
        let text = ending::join(&out);
        if !fits(&text, MAX_DRAFT) {
            return Err(MergeError::TooLong);
        }
        Ok(Merged {
            text,
            notices: all_notices,
        })
    }
}
