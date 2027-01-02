//! What a model call used and what that costs.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// As the provider reported it. Input read from a cache and written to one has its own price, so
/// both stay apart although `prompt_tokens` contains them.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub model: Option<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

/// The price of the call between two views of a run, or `None` when it is not known.
pub fn charge(rates: &BTreeMap<String, Rates>, before: &Value, after: &Value) -> Option<i64> {
    let calls = |view: &Value| Vec::<Usage>::deserialize(&view["run"]["usage"]).ok();
    let mut after = calls(after)?;
    let last = after.pop()?;
    let one = after.len() == calls(before)?.len();
    rates
        .get(last.model.as_deref()?)
        .filter(|_| one)?
        .cost(&last)
}

/// Micro-units per million tokens of one model.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rates {
    pub input: u64,
    pub output: u64,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
}

impl Rates {
    pub fn valid(&self) -> bool {
        [
            Some(self.input),
            Some(self.output),
            self.cache_read,
            self.cache_write,
        ]
        .into_iter()
        .flatten()
        .all(|rate| rate <= 1_000_000_000)
    }

    /// The price in micro-units, rounded up, or `None` when it is not known.
    ///
    /// A cache read is never dearer than other input, so the input rate stands in for a missing
    /// one. A write is dearer by a factor that depends on the model, so nothing stands in for it.
    pub fn cost(&self, usage: &Usage) -> Option<i64> {
        let read = usage.cache_read_tokens.unwrap_or(0);
        let write = usage.cache_write_tokens.unwrap_or(0);
        let plain = usage.prompt_tokens?.checked_sub(read.checked_add(write)?)?;
        let write_rate = if write == 0 { 0 } else { self.cache_write? };
        let micros: u128 = [
            (plain, self.input),
            (read, self.cache_read.unwrap_or(self.input)),
            (write, write_rate),
            (usage.completion_tokens?, self.output),
        ]
        .iter()
        .map(|&(tokens, rate)| u128::from(tokens) * u128::from(rate))
        .sum();
        i64::try_from(micros.div_ceil(1_000_000)).ok()
    }
}
