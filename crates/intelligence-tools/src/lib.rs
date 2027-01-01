pub mod extensions;
pub mod monitor;
pub mod sandbox;

fn digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}
