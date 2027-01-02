//! What a model call used.
use serde::{Deserialize, Serialize};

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
