//! Runs the contract. See `run.sh` for the whole suite.
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
mod races;

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    native::main().await
}
#[cfg(target_arch = "wasm32")]
fn main() {}
