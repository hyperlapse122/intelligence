use serde::{Deserialize, Serialize};

/// Everything a policy can switch off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Ai,
    Analyze,
    Ask,
    Audit,
    Consolidate,
    External,
    Extract,
    Feedback,
    Goals,
    Graph,
    Index,
    Learn,
    Local,
    Memory,
    Notify,
    Read,
    Reason,
    Recommend,
    Resolve,
    Schedule,
}

impl Feature {
    pub const ALL: [Self; 20] = [
        Self::Ai,
        Self::Analyze,
        Self::Ask,
        Self::Audit,
        Self::Consolidate,
        Self::External,
        Self::Extract,
        Self::Feedback,
        Self::Goals,
        Self::Graph,
        Self::Index,
        Self::Learn,
        Self::Local,
        Self::Memory,
        Self::Notify,
        Self::Read,
        Self::Reason,
        Self::Recommend,
        Self::Resolve,
        Self::Schedule,
    ];
}
