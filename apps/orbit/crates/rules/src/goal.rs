use crate::text::{MAX_QUERY, MAX_TITLE, is_block, is_line};
use orbit_types::EventDraft;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The years 1 to 9999.
const EVENT_TIMES: std::ops::RangeInclusive<i64> = -62_135_596_800..=253_402_300_799;
const MAX_EVENT_TITLE: usize = 4096;
const MAX_EVENT_BYTES: usize = 16_384;
/// The parts of an encoded event that do not depend on its content.
const EVENT_ENVELOPE_BYTES: usize = 92;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalError {
    Title,
    Query,
    TooManyEvents,
    Event,
    /// The calendar is gone or never accepted events.
    UnknownTarget,
    /// Two events are equal, also when one names its calendar by an alias.
    DuplicateEvent,
}

/// `targets` maps each calendar name to the calendar it stands for.
pub fn check(
    title: &str,
    query: &str,
    events: &[EventDraft],
    max_events: usize,
    targets: &BTreeMap<String, String>,
) -> Result<(), GoalError> {
    if !is_line(title, MAX_TITLE) {
        return Err(GoalError::Title);
    }
    if !is_block(query, MAX_QUERY) || is_bare_command(query) {
        return Err(GoalError::Query);
    }
    if events.len() > max_events {
        return Err(GoalError::TooManyEvents);
    }
    let mut seen = BTreeSet::new();
    for event in events {
        if !is_event(event) {
            return Err(GoalError::Event);
        }
        let calendar = targets.get(&event.target).ok_or(GoalError::UnknownTarget)?;
        if !seen.insert((calendar, &event.title, event.start, event.end)) {
            return Err(GoalError::DuplicateEvent);
        }
    }
    Ok(())
}

/// `계획:` (plan) names a kind of work and says nothing about it.
fn is_bare_command(query: &str) -> bool {
    const COMMANDS: [&str; 7] = ["조사", "연구", "검토", "계획", "research", "review", "plan"];
    query.split_once(':').is_some_and(|(command, rest)| {
        rest.trim().is_empty() && COMMANDS.contains(&command.trim().to_lowercase().as_str())
    })
}

fn is_event(event: &EventDraft) -> bool {
    let size = EVENT_ENVELOPE_BYTES
        + ascii_json_bytes(&event.target)
        + ascii_json_bytes(&event.title)
        + event.start.to_string().len()
        + event.end.to_string().len();
    !event.target.trim().is_empty()
        && is_line(&event.title, MAX_EVENT_TITLE)
        && EVENT_TIMES.contains(&event.start)
        && EVENT_TIMES.contains(&event.end)
        && event.start < event.end
        && size <= MAX_EVENT_BYTES
}

/// Length as JSON that writes everything outside ASCII as `\uXXXX`.
fn ascii_json_bytes(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '"' | '\\' => 2,
            ' '..='~' => 1,
            _ => 6 * c.len_utf16(),
        })
        .sum()
}
