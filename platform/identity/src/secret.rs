use crate::Error;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use platform_vault::Entropy;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Text that must not reach a log. `Debug` hides it, and there is no `Display`.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);
impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(Zeroizing::new(text.into()))
    }
    /// For the one place that sends it on.
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

fn bytes<const N: usize>(entropy: &dyn Entropy) -> Result<Zeroizing<[u8; N]>, Error> {
    let mut out = Zeroizing::new([0; N]);
    entropy.fill(out.as_mut()).map_err(|_| Error::Random)?;
    Ok(out)
}
pub(crate) fn random<const N: usize>(entropy: &dyn Entropy) -> Result<String, Error> {
    Ok(BASE64.encode(*bytes::<N>(entropy)?))
}
/// 256 bits, for a machine to keep.
pub(crate) fn token(entropy: &dyn Entropy) -> Result<Secret, Error> {
    random::<32>(entropy).map(Secret::new)
}

/// No I, L, O or U, which people misread.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 120 bits in six groups, for a person to copy.
pub(crate) fn code(entropy: &dyn Entropy) -> Result<Secret, Error> {
    let bytes = bytes::<24>(entropy)?;
    let mut out = Zeroizing::new(String::with_capacity(29));
    for (i, byte) in bytes.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        out.push(char::from(LETTERS[usize::from(byte % 32)]));
    }
    Ok(Secret(out))
}

/// What the database keeps of a secret. Every secret here is random and long, so a plain hash
/// cannot be reversed. `purpose` keeps the digests of different uses apart.
pub(crate) fn digest(purpose: &str, secret: &str) -> String {
    let hash = Sha256::new()
        .chain_update(purpose)
        .chain_update([0])
        .chain_update(secret);
    BASE64.encode(hash.finalize())
}
/// As a person types it: any case, with or without the dashes.
pub(crate) fn code_digest(code: &str) -> String {
    let plain = code.chars().filter(|c| c.is_ascii_alphanumeric());
    let plain: Zeroizing<String> = Zeroizing::new(plain.map(|c| c.to_ascii_uppercase()).collect());
    digest("code", &plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_vault::VaultError;

    struct Same;
    impl Entropy for Same {
        fn fill(&self, out: &mut [u8]) -> Result<(), VaultError> {
            (0u8..).zip(out).for_each(|(i, b)| *b = i.wrapping_mul(7));
            Ok(())
        }
    }

    #[test]
    fn a_code_is_read_as_people_type_it() {
        let code = code(&Same).unwrap();
        let text = code.expose();
        assert_eq!((text.len(), text.matches('-').count()), (29, 5));
        let typed = text.replace('-', " ").to_lowercase();
        assert_eq!(code_digest(&typed), code_digest(text));
        assert_ne!(code_digest(&text[1..]), code_digest(text));
    }

    #[test]
    fn a_secret_hides_itself() {
        assert_eq!(
            format!("{:?}", Some(Secret::new("hush"))),
            "Some(Secret(..))"
        );
    }
}
