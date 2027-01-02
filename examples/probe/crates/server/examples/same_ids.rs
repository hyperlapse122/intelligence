//! The server with one change for the tests: the first person gets the same id in every copy.
use platform_vault::{Entropy, VaultError};
use probe_server::Random;
use std::sync::atomic::{AtomicBool, Ordering};

struct SameFirstId(AtomicBool);
impl Entropy for SameFirstId {
    fn fill(&self, out: &mut [u8]) -> Result<(), VaultError> {
        // Only ids have 16 bytes, and the first id is that of the first person.
        if out.len() == 16 && !self.0.swap(true, Ordering::Relaxed) {
            out.fill(7);
            return Ok(());
        }
        Random.fill(out)
    }
}

static SAME: SameFirstId = SameFirstId(AtomicBool::new(false));

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    probe_server::run(&SAME).await
}
