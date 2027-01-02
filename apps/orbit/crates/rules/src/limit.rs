use orbit_types::Limits;
use serde_json::{Map, Value};

/// The longest time a device may show downloaded data without the server.
pub const MAX_OFFLINE_SECONDS: u32 = 86_400;
const MAX_EVENTS: u32 = 256;
const MAX_BUDGET: u32 = 512;

/// The setting has an unknown name or a value outside its range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidLimit(pub String);

/// Reads the operator's settings. A limit that is not set keeps its default.
pub fn from_settings(settings: &Map<String, Value>) -> Result<Limits, InvalidLimit> {
    let mut limits = Limits {
        events: 21,
        budget: 24,
        offline_seconds: MAX_OFFLINE_SECONDS,
    };
    for (name, value) in settings {
        let (slot, range) = match name.as_str() {
            "events" => (&mut limits.events, 0..=MAX_EVENTS),
            "budget" => (&mut limits.budget, 1..=MAX_BUDGET),
            "offline_seconds" => (&mut limits.offline_seconds, 0..=MAX_OFFLINE_SECONDS),
            _ => return Err(InvalidLimit(name.clone())),
        };
        *slot = value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| range.contains(n))
            .ok_or_else(|| InvalidLimit(name.clone()))?;
    }
    Ok(limits)
}

/// Events that one goal may create. One step of the budget stays free for reading.
pub fn events_per_goal(limits: &Limits) -> usize {
    limits
        .events
        .min(MAX_EVENTS)
        .min(limits.budget.saturating_sub(1)) as usize
}
