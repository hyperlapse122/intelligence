//! Encryption of run content with the key that the app sends with each request.
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use base64ct::{Base64UrlUnpadded, Encoding};

const NONCE: usize = 12;

pub struct Seal(Aes256Gcm);

impl Seal {
    /// Reads the seal header.
    pub fn parse(header: &str) -> Option<Self> {
        let mut key = [0; 32];
        let length = Base64UrlUnpadded::decode(header, &mut key).ok()?.len();
        (length == key.len()).then(|| Self(Aes256Gcm::new(&key.into())))
    }

    /// `place` names the row, and the text opens only there.
    pub(crate) fn close(&self, place: &[&str], text: &str) -> Result<String, getrandom::Error> {
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce)?;
        let payload = Payload {
            msg: text.as_bytes(),
            aad: &label(place),
        };
        let sealed = self.0.encrypt(&nonce.into(), payload);
        let mut bytes = nonce.to_vec();
        bytes.extend(sealed.expect("run content is far below the limit of the cipher"));
        Ok(Base64UrlUnpadded::encode_string(&bytes))
    }

    pub(crate) fn open(&self, place: &[&str], sealed: &str) -> Option<String> {
        let bytes = Base64UrlUnpadded::decode_vec(sealed).ok()?;
        let (nonce, msg) = bytes.split_first_chunk::<NONCE>()?;
        let payload = Payload {
            msg,
            aad: &label(place),
        };
        let text = self.0.decrypt(&(*nonce).into(), payload).ok()?;
        String::from_utf8(text).ok()
    }
}

/// Ids hold no slash, so two places never share a label.
fn label(place: &[&str]) -> Vec<u8> {
    format!("harness/1/{}", place.join("/")).into_bytes()
}
