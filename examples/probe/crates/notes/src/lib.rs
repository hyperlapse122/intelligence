//! What a client and the server say about a private note. Both sides use these functions, so there
//! is one wire format.
use serde::{Deserialize, Serialize};

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

/// Characters of one note.
pub const LONGEST: usize = 10_000;

/// A new text for the note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(deny_unknown_fields)]
pub struct Save {
    /// Chosen by the client and kept when it sends the same change again: 1 to 64 characters of
    /// `[A-Za-z0-9_-]`.
    pub request: String,
    pub text: String,
    /// The version that the person changed. 0 when there was no note.
    pub version: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Note {
    pub text: String,
    /// 0 when nothing was saved yet.
    pub version: u32,
    /// Of this version of the text.
    pub summary: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
pub enum NoteError {
    Empty,
    TooLong,
    /// Not what the other side sends.
    Format,
}
impl std::fmt::Display for NoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty => "empty",
            Self::TooLong => "too-long",
            Self::Format => "format",
        })
    }
}
impl std::error::Error for NoteError {}

/// An id that is safe in a path and as a key.
pub fn valid_request(id: &str) -> bool {
    let fits = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    (1..=64).contains(&id.len()) && id.bytes().all(fits)
}
fn checked(save: Save) -> Result<Save, NoteError> {
    if !valid_request(&save.request) {
        Err(NoteError::Format)
    } else if save.text.trim().is_empty() {
        Err(NoteError::Empty)
    } else if save.text.chars().count() > LONGEST {
        Err(NoteError::TooLong)
    } else {
        Ok(save)
    }
}

/// The body that a client sends.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn write_save(save: Save) -> Result<String, NoteError> {
    serde_json::to_string(&checked(save)?).map_err(|_| NoteError::Format)
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn read_save(body: &str) -> Result<Save, NoteError> {
    checked(serde_json::from_str(body).map_err(|_| NoteError::Format)?)
}
/// The note in an answer of the server.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn read_note(body: &str) -> Result<Note, NoteError> {
    serde_json::from_str(body).map_err(|_| NoteError::Format)
}
