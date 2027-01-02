//! Trusted receipt and scheduling orchestration.
use anyhow::{Context, Result, ensure};
use intelligence_core::space::valid_id;
pub use intelligence_transport::{Runner, Signer, is_gone, version};
use serde_json::{Value, json};
pub mod receipts;
pub mod schedules;
