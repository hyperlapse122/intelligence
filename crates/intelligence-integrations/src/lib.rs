use anyhow::{Context, Result, bail, ensure};
use hmac::{Hmac, Mac};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use url::Url;

pub mod oauth;
pub mod plugins;
pub mod policy;
pub mod programs;
mod providers;
pub use providers::{domestic, execute, recover_kat};

fn string(v: &V) -> Result<&str> {
    v.as_str().context("expected string")
}
fn now() -> Result<Duration> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?)
}
fn sign(secret: &[u8], data: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts arbitrary keys");
    mac.update(data.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}
fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

// Preserve ASCII JSON for signatures and existing continuation records.
fn encode(value: &V) -> String {
    let mut sorted = value.clone();
    sorted.sort_all_objects();
    let mut out = String::new();
    for c in sorted.to_string().chars() {
        if c < '\x7f' {
            out.push(c)
        } else {
            for u in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{u:04x}"))
            }
        }
    }
    out
}
fn identifier(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(5))
        .build()?)
}
async fn read(mut response: reqwest::Response, max: usize) -> Result<V> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("response unavailable"))?
    {
        ensure!(body.len() + chunk.len() <= max, "response too large");
        body.extend(chunk);
    }
    Ok(serde_json::from_slice(&body)?)
}

/// Execute a reviewed JavaScript guest through the configured isolated backend.
pub fn sandbox(config: &V, script: &str, key: &str) -> Result<String> {
    intelligence_tools::sandbox::execute(config, "sandbox_exec", &json!({"script":script}), key)
}
