//! Three-way merge of a draft that two people or devices changed from the same base.
//!
//! Changes on different lines are merged and listed. When both changed the same line, or one
//! moved what the other changed, a person decides. Nothing here looks at meaning: two lines
//! that contradict each other merge, and the list of changes is what shows it.

mod diff;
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
    /// Lines end with a carriage return and a line feed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crlf: bool,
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
    let crlf = line_ending(base, mine, theirs);
    let sides = [base, mine, theirs].map(split);
    let conflict = Conflict {
        segments: line::merge(&sides),
        crlf,
    };
    if conflict.choices() > 0 {
        return Ok(Merge::Conflicted(conflict));
    }
    match conflict.pick(&[]) {
        Ok(merged) => Ok(Merge::Merged(merged)),
        // Each draft fits and both changes together do not, so only one of them can stay whole.
        Err(_) => {
            let [base, mine, theirs] = sides;
            Ok(Merge::Conflicted(Conflict {
                segments: vec![Segment::Choice {
                    base,
                    mine,
                    theirs,
                    combined: None,
                }],
                crlf,
            }))
        }
    }
}

/// The draft that a person's decision gives. `mine` and `theirs` are the merged drafts.
pub fn resolve(
    conflict: &Conflict,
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
        Resolution::Picks(picks) => conflict.pick(picks),
    }
}

impl Conflict {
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
                    Pick::Text(text) => out.extend(split(text)),
                },
            }
        }
        let text = out.join(if self.crlf { "\r\n" } else { "\n" });
        if !fits(&text, MAX_DRAFT) {
            return Err(MergeError::TooLong);
        }
        Ok(Merged {
            text,
            notices: all_notices,
        })
    }
}

fn split(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n")
        .split(['\n', '\r'])
        .map(str::to_owned)
        .collect()
}

/// Line endings are invisible, so they follow the side that changed them and are not listed.
fn line_ending(base: &str, mine: &str, theirs: &str) -> bool {
    let crlf = |text: &str| {
        let breaks = text.matches('\n').count();
        (breaks > 0).then(|| text.matches("\r\n").count() == breaks)
    };
    let base = crlf(base);
    let (mine, theirs) = (crlf(mine).or(base), crlf(theirs).or(base));
    let chosen = if mine == base { theirs } else { mine };
    chosen.unwrap_or(false) && (theirs == base || mine == base || mine == theirs)
}
