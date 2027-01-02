//! Encryption of stored values.
//!
//! A deployment key wraps one random data key per space. The data key never leaves the process
//! unwrapped. Every purpose uses its own key, derived from the data key with an HKDF label.
//! Randomness is injected, so the crate builds for WASM without choosing a source.
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"PV01";
const NONCE: usize = 12;
type Secret = Zeroizing<[u8; 32]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultError {
    /// The source of randomness failed. Nothing was sealed.
    Random,
    /// Wrong key, wrong place or changed bytes. They are not told apart on purpose.
    Open,
    /// The wrapping key of this version is not in the keyring.
    UnknownKey(u32),
    /// A keyring needs at least one key and no version twice.
    Keyring,
}
impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Random => f.write_str("no randomness available"),
            Self::Open => f.write_str("the sealed value does not belong here"),
            Self::UnknownKey(v) => write!(f, "deployment key {v} is missing"),
            Self::Keyring => f.write_str("the deployment keys are empty or repeat a version"),
        }
    }
}
impl std::error::Error for VaultError {}

/// A cryptographically secure source of random bytes.
pub trait Entropy: Send + Sync {
    fn fill(&self, out: &mut [u8]) -> Result<(), VaultError>;
}

/// Where a sealed value lives. A value opens only in the place it was sealed for.
struct Place<'a> {
    app: &'a str,
    table: &'a str,
    space: &'a str,
    key: &'a [&'a str],
    version: i64,
}
impl Place<'_> {
    /// Length-prefixed, so `["a", "bc"]` and `["ab", "c"]` differ.
    fn bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for part in [self.app, self.table, self.space].iter().chain(self.key) {
            push(&mut out, part.as_bytes());
        }
        out.extend_from_slice(&self.version.to_be_bytes());
        out
    }
}
fn push(out: &mut Vec<u8>, part: &[u8]) {
    out.extend_from_slice(&(part.len() as u64).to_be_bytes());
    out.extend_from_slice(part);
}

/// What a derived key is for. Each purpose has its own HKDF label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Audit,
    /// The key an app hands to the agent harness for one run.
    Run,
}

fn derive(secret: &[u8; 32], label: &str, context: &[u8]) -> Secret {
    let mut info = b"platform-vault/1/".to_vec();
    push(&mut info, label.as_bytes());
    info.extend_from_slice(context);
    let mut out = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(None, secret)
        .expand(&info, out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    out
}
fn seal(
    key: &Secret,
    aad: &[u8],
    plain: &[u8],
    entropy: &dyn Entropy,
) -> Result<Vec<u8>, VaultError> {
    let mut nonce = [0; NONCE];
    entropy.fill(&mut nonce)?;
    let body = Aes256Gcm::new((&**key).into())
        .encrypt(&nonce.into(), Payload { msg: plain, aad })
        .map_err(|_| VaultError::Open)?;
    Ok([nonce.as_slice(), &body].concat())
}
fn open(key: &Secret, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, VaultError> {
    let (nonce, body) = sealed
        .split_first_chunk::<NONCE>()
        .ok_or(VaultError::Open)?;
    Aes256Gcm::new((&**key).into())
        .decrypt(&(*nonce).into(), Payload { msg: body, aad })
        .map_err(|_| VaultError::Open)
}

/// The deployment keys. The highest version wraps, every version unwraps.
///
/// To rotate: add a key with a higher version, call [`Keyring::rewrap`] for every stored data key,
/// then remove the old key. Sealed rows do not change.
pub struct Keyring {
    app: String,
    keys: Vec<(u32, Secret)>,
}
impl Keyring {
    pub fn new(
        app: impl Into<String>,
        keys: impl IntoIterator<Item = (u32, [u8; 32])>,
    ) -> Result<Self, VaultError> {
        let mut keys: Vec<_> = keys
            .into_iter()
            .map(|(v, k)| (v, derive(&k, "wrap", &[])))
            .collect();
        keys.sort_by_key(|(version, _)| *version);
        if keys.is_empty() || keys.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(VaultError::Keyring);
        }
        Ok(Self {
            app: app.into(),
            keys,
        })
    }
    fn aad(&self, space: &str, version: u32) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        push(&mut out, self.app.as_bytes());
        push(&mut out, space.as_bytes());
        out.extend_from_slice(&version.to_be_bytes());
        out
    }
    fn wrap(
        &self,
        space: &str,
        key: &[u8; 32],
        entropy: &dyn Entropy,
    ) -> Result<Vec<u8>, VaultError> {
        let (version, wrapping) = self.keys.last().ok_or(VaultError::Keyring)?;
        let sealed = seal(wrapping, &self.aad(space, *version), key, entropy)?;
        Ok([&version.to_be_bytes(), sealed.as_slice()].concat())
    }
    /// A new data key for `space` and the wrapped form to store.
    pub fn create(
        &self,
        space: &str,
        entropy: &dyn Entropy,
    ) -> Result<(Vault, Vec<u8>), VaultError> {
        let mut key = Zeroizing::new([0; 32]);
        entropy.fill(key.as_mut())?;
        let wrapped = self.wrap(space, &key, entropy)?;
        Ok((Vault::new(&self.app, space, &key), wrapped))
    }
    fn unwrap_key(&self, space: &str, wrapped: &[u8]) -> Result<Secret, VaultError> {
        let (version, sealed) = wrapped.split_first_chunk::<4>().ok_or(VaultError::Open)?;
        let version = u32::from_be_bytes(*version);
        let (_, wrapping) = self
            .keys
            .iter()
            .find(|(v, _)| *v == version)
            .ok_or(VaultError::UnknownKey(version))?;
        let plain = Zeroizing::new(open(wrapping, &self.aad(space, version), sealed)?);
        Ok(Zeroizing::new(
            plain.as_slice().try_into().map_err(|_| VaultError::Open)?,
        ))
    }
    pub fn open(&self, space: &str, wrapped: &[u8]) -> Result<Vault, VaultError> {
        Ok(Vault::new(
            &self.app,
            space,
            &*self.unwrap_key(space, wrapped)?,
        ))
    }
    /// The same data key under the newest deployment key, or `None` when it is already there.
    pub fn rewrap(
        &self,
        space: &str,
        wrapped: &[u8],
        entropy: &dyn Entropy,
    ) -> Result<Option<Vec<u8>>, VaultError> {
        let key = self.unwrap_key(space, wrapped)?;
        let newest = self.keys.last().ok_or(VaultError::Keyring)?.0;
        if wrapped.starts_with(&newest.to_be_bytes()) {
            return Ok(None);
        }
        self.wrap(space, &key, entropy).map(Some)
    }
}

/// The open data key of one space.
pub struct Vault {
    app: String,
    space: String,
    data: Secret,
    lookup: Secret,
    root: Secret,
}
impl Vault {
    fn new(app: &str, space: &str, key: &[u8; 32]) -> Self {
        Self {
            app: app.into(),
            space: space.into(),
            data: derive(key, "data", &[]),
            lookup: derive(key, "lookup", &[]),
            root: Zeroizing::new(*key),
        }
    }
    fn place<'a>(&'a self, table: &'a str, key: &'a [&'a str], version: i64) -> Place<'a> {
        Place {
            app: &self.app,
            table,
            space: &self.space,
            key,
            version,
        }
    }
    /// `version` is the version the row has once the write is committed.
    pub fn seal(
        &self,
        table: &str,
        key: &[&str],
        version: i64,
        plain: &[u8],
        entropy: &dyn Entropy,
    ) -> Result<Vec<u8>, VaultError> {
        let place = self.place(table, key, version).bytes();
        let sealed = seal(&self.data, &place, plain, entropy)?;
        Ok([MAGIC.as_slice(), &sealed].concat())
    }
    pub fn open(
        &self,
        table: &str,
        key: &[&str],
        version: i64,
        sealed: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        let body = sealed
            .strip_prefix(MAGIC.as_slice())
            .ok_or(VaultError::Open)?;
        open(&self.data, &self.place(table, key, version).bytes(), body)
    }
    /// A stable keyed tag to find a row by a private value. Equal values of two columns or two
    /// spaces have different tags.
    pub fn tag(&self, table: &str, column: &str, value: &str) -> String {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&*self.lookup).expect("HMAC takes a key of any length");
        let mut message = Vec::new();
        for part in [&self.app, table, &self.space, column, value] {
            push(&mut message, part.as_bytes());
        }
        mac.update(&message);
        mac.finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
    /// A key for use outside this crate. `context` separates keys of one purpose, such as runs.
    pub fn key(&self, purpose: Purpose, context: &str) -> Secret {
        let label = match purpose {
            Purpose::Audit => "audit",
            Purpose::Run => "run",
        };
        derive(&self.root, label, context.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    #[derive(Default)]
    struct Counting(AtomicU8);
    impl Entropy for Counting {
        fn fill(&self, out: &mut [u8]) -> Result<(), VaultError> {
            out.fill(self.0.fetch_add(1, Ordering::Relaxed));
            Ok(())
        }
    }
    struct Broken;
    impl Entropy for Broken {
        fn fill(&self, _: &mut [u8]) -> Result<(), VaultError> {
            Err(VaultError::Random)
        }
    }
    fn ring(app: &str) -> Keyring {
        Keyring::new(app, [(1, [7; 32])]).unwrap()
    }

    #[test]
    fn a_value_opens_only_in_its_own_place() {
        let random = Counting::default();
        let (vault, wrapped) = ring("orbit").create("ann", &random).unwrap();
        let sealed = vault
            .seal("note", &["a", "bc"], 3, b"text", &random)
            .unwrap();
        assert_eq!(
            vault.open("note", &["a", "bc"], 3, &sealed).unwrap(),
            b"text"
        );
        for (table, key, version) in [
            ("task", ["a", "bc"], 3),
            ("note", ["ab", "c"], 3),
            ("note", ["a", "bc"], 2),
        ] {
            assert_eq!(
                vault.open(table, &key, version, &sealed),
                Err(VaultError::Open)
            );
        }
        // The same data key under another app or space: only the associated data differs.
        let key = ring("orbit").unwrap_key("ann", &wrapped).unwrap();
        for other in [
            Vault::new("probe", "ann", &key),
            Vault::new("orbit", "bob", &key),
        ] {
            assert_eq!(
                other.open("note", &["a", "bc"], 3, &sealed),
                Err(VaultError::Open)
            );
        }
    }

    #[test]
    fn a_changed_byte_is_found() {
        let random = Counting::default();
        let (vault, _) = ring("orbit").create("ann", &random).unwrap();
        let sealed = vault.seal("note", &["a"], 1, b"text", &random).unwrap();
        for at in 0..sealed.len() {
            let mut bad = sealed.clone();
            bad[at] ^= 1;
            assert_eq!(vault.open("note", &["a"], 1, &bad), Err(VaultError::Open));
        }
        assert_eq!(vault.open("note", &["a"], 1, &[]), Err(VaultError::Open));
    }

    #[test]
    fn rotation_rewraps_the_key_and_keeps_the_rows() {
        let random = Counting::default();
        let (vault, wrapped) = ring("orbit").create("ann", &random).unwrap();
        let sealed = vault.seal("note", &["a"], 1, b"text", &random).unwrap();
        let tag = vault.tag("note", "title", "x");

        let both = Keyring::new("orbit", [(2, [8; 32]), (1, [7; 32])]).unwrap();
        let moved = both.rewrap("ann", &wrapped, &random).unwrap().unwrap();
        assert_eq!(both.rewrap("ann", &moved, &random), Ok(None));

        let new = Keyring::new("orbit", [(2, [8; 32])]).unwrap();
        assert_eq!(
            new.open("ann", &wrapped).err(),
            Some(VaultError::UnknownKey(1))
        );
        let vault = new.open("ann", &moved).unwrap();
        assert_eq!(vault.open("note", &["a"], 1, &sealed).unwrap(), b"text");
        assert_eq!(vault.tag("note", "title", "x"), tag);
        assert_eq!(new.open("bob", &moved).err(), Some(VaultError::Open));
    }

    #[test]
    fn tags_and_derived_keys_are_separate() {
        let random = Counting::default();
        let (ann, _) = ring("orbit").create("ann", &random).unwrap();
        let tags = [
            ann.tag("note", "title", "x"),
            ann.tag("note", "title", "y"),
            ann.tag("note", "name", "x"),
            ann.tag("task", "title", "x"),
        ];
        let keys = [
            *ann.key(Purpose::Audit, ""),
            *ann.key(Purpose::Run, ""),
            *ann.key(Purpose::Run, "1"),
            *ann.data,
            *ann.lookup,
        ];
        for i in 0..4 {
            assert!(tags[i + 1..].iter().all(|t| *t != tags[i]));
            assert!(keys[i + 1..].iter().all(|k| *k != keys[i]));
        }
    }

    #[test]
    fn nothing_is_sealed_without_randomness() {
        let (vault, _) = ring("orbit").create("ann", &Counting::default()).unwrap();
        assert_eq!(
            vault.seal("note", &["a"], 1, b"text", &Broken),
            Err(VaultError::Random)
        );
        assert_eq!(
            ring("orbit").create("ann", &Broken).err(),
            Some(VaultError::Random)
        );
        assert_eq!(Keyring::new("orbit", []).err(), Some(VaultError::Keyring));
    }
}
