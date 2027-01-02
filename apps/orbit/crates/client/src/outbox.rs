use crate::{message::RefusedEvent, state::Rows};
use orbit_rules::{goal, limit};
use orbit_types::{ErrorCode, EventDraft, RequestId, Space, SubmitGoal};
use serde::{Deserialize, Serialize};

const MAX_QUEUE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedGoal {
    #[serde(flatten)]
    pub goal: SubmitGoal,
    /// Why the server refused it last time. It stays queued until the person changes it.
    pub refused: Option<ErrorCode>,
}

/// What the person entered for a goal.
pub(crate) struct NewGoal {
    pub title: String,
    pub query: String,
    pub events: Vec<EventDraft>,
    pub replaces: Option<RequestId>,
}

/// Adds the goal, or puts it in the place of the one it corrects.
pub(crate) fn queue(
    goals: &mut Vec<QueuedGoal>,
    new: NewGoal,
    request_id: RequestId,
    space: &Space,
    rows: &Rows,
) -> Result<(), RefusedEvent> {
    if *space != Space::Personal && !new.events.is_empty() {
        return Err(RefusedEvent::EventsInTeam);
    }
    goal::check(
        &new.title,
        &new.query,
        &new.events,
        limit::events_per_goal(&rows.limits),
        &rows.targets,
    )
    .map_err(RefusedEvent::Goal)?;
    let item = QueuedGoal {
        goal: SubmitGoal {
            request_id,
            title: new.title.trim().to_owned(),
            query: new.query.trim().to_owned(),
            events: new.events,
        },
        refused: None,
    };
    let mut changed = goals.clone();
    match new.replaces {
        Some(id) => *find(&mut changed, &id).ok_or(RefusedEvent::Gone)? = item,
        None => changed.push(item),
    }
    let size = serde_json::to_vec(&changed).map_or(usize::MAX, |bytes| bytes.len());
    if size > MAX_QUEUE_BYTES {
        return Err(RefusedEvent::QueueFull);
    }
    *goals = changed;
    Ok(())
}

pub(crate) fn find<'a>(goals: &'a mut [QueuedGoal], id: &RequestId) -> Option<&'a mut QueuedGoal> {
    goals.iter_mut().find(|item| item.goal.request_id == *id)
}
