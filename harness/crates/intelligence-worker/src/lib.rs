//! Cloudflare Workers adapter for the portable run engine.

#[cfg(target_arch = "wasm32")]
mod runtime;
