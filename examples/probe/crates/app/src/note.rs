//! One private note for each person. The database sees only sealed bytes.
use crate::refusal::Refusal;
use platform_identity::{Access, Intent, jobs::Task};
use platform_store::{Column, Feature, Key, Keyed, Kind, Plan, Row, Table};
use platform_vault::Entropy;
use probe_notes::{Note, Save};
use serde::{Deserialize, Serialize};

pub const NOTES: Feature = Feature("notes");
static NOTE: Table = Table::new(
    "note",
    &[Column::new("id", Kind::Text)],
    &[Column::new("sealed", Kind::Blob)],
    &[NOTES],
    &[NOTES],
);
pub static TASK: Task = Task {
    name: "probe",
    tables: &[&NOTE],
    collections: &[],
};
/// The id of the one note in a space.
const ONLY: &str = "private";

#[derive(Default, Serialize, Deserialize)]
pub struct Stored {
    pub text: String,
    pub summary: Option<Summary>,
}
#[derive(Serialize, Deserialize)]
pub struct Summary {
    /// The request that asked for it, which is also the id of its run.
    pub request: String,
    pub text: String,
}

fn key(access: &Access<'_>) -> Key {
    Key::new(&NOTE, access.space(), [ONLY])
}

/// The note with its version, which is 0 without a note.
pub async fn load(access: &Access<'_>) -> Result<(u32, Stored), Refusal> {
    let Some(row) = access.one(Keyed::one(key(access))).await? else {
        return Ok((0, Stored::default()));
    };
    let version = row.version().map_err(platform_identity::Error::from)?;
    let sealed = row.blob("sealed").map_err(platform_identity::Error::from)?;
    let plain = access
        .vault()?
        .open(NOTE.name, &[ONLY], version, sealed)
        .map_err(platform_identity::Error::from)?;
    let stored = serde_json::from_slice(&plain).map_err(|_| Refusal::Broken("a stored note"))?;
    let version = u32::try_from(version).map_err(|_| Refusal::Broken("the version"))?;
    Ok((version, stored))
}
/// Replaces the note if it still has `version`. A request that was committed before changes
/// nothing.
pub async fn store(
    access: &Access<'_>,
    entropy: &dyn Entropy,
    (request, action): (&str, &'static str),
    version: u32,
    note: &Stored,
) -> Result<(), Refusal> {
    let vault = access.vault()?;
    let (version, next) = (i64::from(version), i64::from(version) + 1);
    let plain = serde_json::to_string(note).map_err(|_| Refusal::Broken("a note"))?;
    let sealed = vault
        .seal(NOTE.name, &[ONLY], next, plain.as_bytes(), entropy)
        .map_err(platform_identity::Error::from)?;
    let row = Row::new().set("sealed", sealed);
    let plan = match version {
        0 => Plan::new().insert(key(access), row),
        _ => Plan::new().update(key(access), version, row),
    };
    let intent = Intent::Request {
        id: request.into(),
        // With a key, because a plain hash of a short note can be guessed.
        digest: vault.tag("receipt", action, &format!("{version} {plain}")),
        action,
    };
    access.commit(plan, intent).await?;
    Ok(())
}

pub async fn read(access: &Access<'_>) -> Result<Note, Refusal> {
    let (version, stored) = load(access).await?;
    Ok(Note {
        text: stored.text,
        version,
        summary: stored.summary.map(|s| s.text),
    })
}
/// A new text has no summary yet.
pub async fn save(access: &Access<'_>, entropy: &dyn Entropy, save: Save) -> Result<Note, Refusal> {
    let note = Stored {
        text: save.text,
        summary: None,
    };
    let request = (save.request.as_str(), "note.save");
    store(access, entropy, request, save.version, &note).await?;
    read(access).await
}
