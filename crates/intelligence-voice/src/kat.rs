//! Pure validation used before an authorized host persists and sends a call.
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::BTreeMap;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Signature,
    Conflict,
}
fn mac(key: &[u8], message: &[u8]) -> Result<Vec<u8>, Error> {
    let mut h = HmacSha256::new_from_slice(key).map_err(|_| Error::Invalid)?;
    h.update(message);
    Ok(h.finalize().into_bytes().to_vec())
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn domestic(number: &str) -> Result<String, Error> {
    let n = if let Some(rest) = number.strip_prefix("+82") {
        format!("0{rest}")
    } else {
        number.into()
    };
    let b = n.as_bytes();
    if !(9..=11).contains(&b.len())
        || b[0] != b'0'
        || !(b'1'..=b'9').contains(&b[1])
        || !b.iter().all(u8::is_ascii_digit)
    {
        return Err(Error::Invalid);
    }
    Ok(n)
}
pub fn operation(secret: &[u8], account: &str, caller: &str, key: &str) -> Result<String, Error> {
    if secret.len() < 32 || !identifier(account, 128) || !domestic(caller)?.starts_with("070") {
        return Err(Error::Invalid);
    }
    Ok(hex(&mac(
        secret,
        format!("kat:{account}:{}:dial:{key}", domestic(caller)?).as_bytes(),
    )?))
}
fn identifier(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
pub fn verify_webhook(
    secret: &[u8],
    origin: &str,
    path: &str,
    pairs: &[(String, String)],
    signature: &str,
) -> Result<BTreeMap<String, String>, Error> {
    if secret.is_empty()
        || !origin.starts_with("https://")
        || pairs.len() > 64
        || pairs.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > 16384
    {
        return Err(Error::Invalid);
    }
    let mut fields = BTreeMap::new();
    for (key, value) in pairs {
        if !identifier(key, 128) || fields.insert(key.clone(), value.clone()).is_some() {
            return Err(Error::Invalid);
        }
    }
    let mut data = format!("{origin}{path}");
    for (key, value) in &fields {
        data.push_str(key);
        data.push_str(value);
    }
    let expected = STANDARD.encode(mac(secret, data.as_bytes())?);
    if !bool::from(expected.as_bytes().ct_eq(signature.as_bytes())) {
        return Err(Error::Signature);
    }
    Ok(fields)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Queued,
    Initiated,
    Ringing,
    InProgress,
    Completed,
    Busy,
    NoAnswer,
    Failed,
    Canceled,
    Rejected,
    Expired,
}
impl State {
    fn rank(self) -> Option<u8> {
        match self {
            Self::Queued => Some(0),
            Self::Initiated => Some(1),
            Self::Ringing => Some(2),
            Self::InProgress => Some(3),
            _ => None,
        }
    }
}
#[derive(Debug)]
pub struct Call {
    pub operation: String,
    pub target: String,
    pub id: Option<String>,
    pub expires: u64,
    pub state: State,
    pub duration: Option<u32>,
    pub grant_hash: Option<[u8; 32]>,
    pub used: bool,
    pub delivered: bool,
}
impl Call {
    pub fn observe(&mut self, id: &str, state: State, duration: Option<u32>) -> Result<(), Error> {
        if !identifier(id, 128)
            || self.id.as_deref().is_some_and(|old| old != id)
            || duration.is_some_and(|d| d > 99_999_999)
        {
            return Err(Error::Invalid);
        }
        if self.state.rank().is_none() {
            if state == self.state {
                if self.duration.is_none() {
                    self.duration = duration
                }
                return Ok(());
            }
            if state.rank().is_some() {
                return Ok(());
            }
            return Err(Error::Conflict);
        }
        if matches!((self.state.rank(),state.rank()),(Some(a),Some(b)) if b<a) {
            return Ok(());
        }
        self.id = Some(id.into());
        self.state = state;
        self.duration = duration;
        Ok(())
    }
}
/// Authenticated KAT call handle. Keep the secret and returned value server-side.
pub fn handle(secret: &[u8], account: &str, caller: &str, id: &str) -> Result<String, Error> {
    if secret.len() < 32 || !identifier(account, 128) || !identifier(id, 128) {
        return Err(Error::Invalid);
    }
    let caller = domestic(caller)?;
    let signature = hex(&mac(
        secret,
        format!("kat:{account}:{caller}:{id}").as_bytes(),
    )?);
    Ok(format!("kat.{id}.{signature}"))
}
pub fn verify_handle<'a>(
    secret: &[u8],
    account: &str,
    caller: &str,
    value: &'a str,
) -> Result<&'a str, Error> {
    let mut parts = value.split('.');
    let prefix = parts.next();
    let id = parts.next().ok_or(Error::Invalid)?;
    let sig = parts.next().ok_or(Error::Invalid)?;
    if prefix != Some("kat") || parts.next().is_some() || sig.len() != 64 {
        return Err(Error::Invalid);
    }
    let expected = handle(secret, account, caller, id)?;
    if !bool::from(expected.as_bytes().ct_eq(value.as_bytes())) {
        return Err(Error::Signature);
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_signatures_and_monotonic_status() {
        let secret = b"abcdefghijklmnopqrstuvwxyz123456";
        let pairs = vec![("CallId".into(), "one".into())];
        let sig = STANDARD.encode(mac(secret, b"https://x/status/oneCallIdone").unwrap());
        assert!(verify_webhook(secret, "https://x", "/status/one", &pairs, &sig).is_ok());
        assert_eq!(
            verify_webhook(secret, "https://x", "/status/one", &pairs, "bad"),
            Err(Error::Signature)
        );
        let mut call = Call {
            operation: "x".into(),
            target: "01012345678".into(),
            id: None,
            expires: 1,
            state: State::Queued,
            duration: None,
            grant_hash: None,
            used: false,
            delivered: false,
        };
        call.observe("one", State::Completed, Some(4)).unwrap();
        call.observe("one", State::Ringing, None).unwrap();
        assert_eq!(call.state, State::Completed);
        assert_eq!(call.observe("one", State::Busy, None), Err(Error::Conflict));
    }
}
