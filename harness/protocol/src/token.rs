//! One Ed25519 signature for one request.
//!
//! A token is `harness1.<key id>.<claims>.<signature>`. Claims are JSON, the last two parts are
//! base64url without padding, and the signature covers everything before the last dot. The format
//! names no algorithm, so a caller cannot choose one.
use crate::{space_id, valid_id};
use base64ct::{Base64UrlUnpadded, Encoding};
use ed25519_dalek::{Signature, Signer, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub use ed25519_dalek::SigningKey;

const PREFIX: &str = "harness1.";
pub const MAX_LIFETIME_SECONDS: u64 = 300;
/// How far the clock of an app may run ahead of the harness.
const CLOCK_SKEW_SECONDS: u64 = 30;

/// Times are Unix seconds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claims {
    pub app: String,
    /// The deployment the request is for, so that a test token is useless in production.
    pub environment: String,
    /// The app's own name for the space, without the app id.
    pub space: String,
    /// The model routes that this request may start or continue.
    pub routes: BTreeSet<String>,
    pub method: String,
    /// Path and query exactly as sent.
    pub path: String,
    pub body_sha256: String,
    /// The run version in `If-Match`, when the request has one.
    pub version: Option<u64>,
    /// Chosen by the app and used once.
    pub request: String,
    pub issued: u64,
    pub expires: u64,
}

/// The parts of a request that a token covers.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub version: Option<u64>,
    pub body: &'a [u8],
}

impl Call<'_> {
    pub fn body_sha256(&self) -> String {
        Base64UrlUnpadded::encode_string(&Sha256::digest(self.body))
    }
}

pub fn sign(key: &SigningKey, key_id: &str, claims: &Claims) -> String {
    let claims = serde_json::to_vec(claims).expect("claims have string keys");
    let signed = format!(
        "{PREFIX}{key_id}.{}",
        Base64UrlUnpadded::encode_string(&claims)
    );
    let signature = key.sign(signed.as_bytes()).to_bytes();
    format!("{signed}.{}", Base64UrlUnpadded::encode_string(&signature))
}

/// Reads a registered public key. Refuses keys for which anyone can make a signature.
pub fn public_key(encoded: &str) -> Option<VerifyingKey> {
    let mut bytes = [0; 32];
    let length = Base64UrlUnpadded::decode(encoded, &mut bytes).ok()?.len();
    let key = VerifyingKey::from_bytes(&bytes).ok()?;
    (length == bytes.len() && !key.is_weak()).then_some(key)
}

/// A well-formed token whose signature is not checked yet.
pub struct Token<'a> {
    signed: &'a str,
    signature: Signature,
    key_id: &'a str,
    claims: Claims,
}

impl<'a> Token<'a> {
    pub fn parse(authorization: &'a str) -> Option<Self> {
        let (signed, signature) = authorization.strip_prefix("Bearer ")?.rsplit_once('.')?;
        let (key_id, claims) = signed.strip_prefix(PREFIX)?.split_once('.')?;
        let signature = Base64UrlUnpadded::decode_vec(signature).ok()?;
        let claims = Base64UrlUnpadded::decode_vec(claims).ok()?;
        let claims: Claims = serde_json::from_slice(&claims).ok()?;
        let lifetime = claims.expires.checked_sub(claims.issued)?;
        (valid_id(key_id)
            && space_id(&claims.app, &claims.space).is_some()
            && valid_id(&claims.request)
            && (1..=MAX_LIFETIME_SECONDS).contains(&lifetime))
        .then_some(Self {
            signed,
            signature: Signature::from_slice(&signature).ok()?,
            key_id,
            claims,
        })
    }

    /// Where to look for the public key. Nothing else may be used before `verify`.
    pub fn signer(&self) -> (&str, &str) {
        (&self.claims.app, self.key_id)
    }

    /// Returns the claims when the token is genuine and valid here, now and for this request.
    pub fn verify(
        self,
        key: &VerifyingKey,
        environment: &str,
        now: u64,
        call: &Call<'_>,
    ) -> Option<Claims> {
        key.verify_strict(self.signed.as_bytes(), &self.signature)
            .ok()?;
        let claims = self.claims;
        (claims.environment == environment
            && claims.issued <= now.saturating_add(CLOCK_SKEW_SECONDS)
            && now < claims.expires
            && claims.method == call.method
            && claims.path == call.path
            && claims.version == call.version
            && claims.body_sha256 == call.body_sha256())
        .then_some(claims)
    }
}
