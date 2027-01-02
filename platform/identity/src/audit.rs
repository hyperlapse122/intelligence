//! The audit chain of a space. Each entry is sealed and holds the hash of the one before it. The
//! head is sealed with the number and hash of the last entry. Reading and writing check that end.
use crate::{
    Error, Store,
    tables::{AUDIT, AUDIT_HEAD},
};
use platform_store::{Key, Keyed, Op, Plan, Row, Space};
use platform_vault::{Entropy, Vault, VaultError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One committed request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub sequence: i64,
    /// Seconds since 1970, from the clock of the host.
    pub at: i64,
    /// Such as `person:<id>`.
    pub actor: String,
    pub feature: String,
    pub action: String,
}
#[derive(Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    entry: Entry,
    previous: [u8; 32],
}
/// A page of the audit, oldest first.
#[derive(Debug)]
pub struct History {
    pub entries: Vec<Entry>,
    /// Where the next page starts. `None` at the end.
    pub next: Option<i64>,
}

const END: usize = 40;
/// The number and hash of the last entry.
#[derive(Clone, Copy, PartialEq, Eq)]
struct End {
    sequence: i64,
    hash: [u8; 32],
}
impl End {
    const NONE: Self = Self {
        sequence: 0,
        hash: [0; 32],
    };
    fn seal(
        self,
        vault: &Vault,
        version: i64,
        entropy: &dyn Entropy,
    ) -> Result<Vec<u8>, VaultError> {
        let mut plain = [0; END];
        plain[..8].copy_from_slice(&self.sequence.to_be_bytes());
        plain[8..].copy_from_slice(&self.hash);
        vault.seal(AUDIT_HEAD.name, &["head"], version, &plain, entropy)
    }
    fn open(vault: &Vault, head: &Row) -> Option<Self> {
        let sealed = head.blob("sealed").ok()?;
        let plain = vault.open(AUDIT_HEAD.name, &["head"], head.version().ok()?, sealed);
        let plain: [u8; END] = plain.ok()?.try_into().ok()?;
        let (sequence, hash) = plain.split_first_chunk::<8>()?;
        Some(Self {
            sequence: i64::from_be_bytes(*sequence),
            hash: hash.try_into().ok()?,
        })
    }
}

fn head_key(space: &Space) -> Key {
    Key::new(&AUDIT_HEAD, space, ["head"])
}
fn all(space: &Space) -> Key {
    Key::new(&AUDIT, space, [] as [i64; 0])
}
/// The head of an empty chain. Only the creator of a space writes it, so a missing head is an error.
pub(crate) fn first(vault: &Vault, space: &Space, entropy: &dyn Entropy) -> Result<Op, Error> {
    let sealed = End::NONE.seal(vault, 1, entropy)?;
    Ok(Op::Insert(
        head_key(space),
        Row::new().set("sealed", sealed),
    ))
}

/// Writes and reads the chain of one space.
pub(crate) struct Ledger<'a> {
    pub vault: Vault,
    pub entropy: &'a dyn Entropy,
    pub now: i64,
}
impl Ledger<'_> {
    fn record(&self, row: &Row) -> Option<(Record, [u8; 32])> {
        let sequence = row.int("sequence").ok()?;
        let sealed = row.blob("sealed").ok()?;
        let plain = self
            .vault
            .open(AUDIT.name, &[&sequence.to_string()], 1, sealed);
        let record: Record = serde_json::from_slice(&plain.ok()?).ok()?;
        (record.entry.sequence == sequence).then(|| (record, Sha256::digest(sealed).into()))
    }
    /// The end of the chain, if the head and the last entry agree.
    fn end(&self, head: &[Row], last: &[Row]) -> Result<(i64, End), Error> {
        let head = head.first().ok_or(Error::Tampered)?;
        let end = End::open(&self.vault, head).ok_or(Error::Tampered)?;
        let found = match last.first() {
            None => End::NONE,
            Some(row) => {
                let (record, hash) = self.record(row).ok_or(Error::Tampered)?;
                End {
                    sequence: record.entry.sequence,
                    hash,
                }
            }
        };
        if found == end {
            Ok((head.version()?, end))
        } else {
            Err(Error::Tampered)
        }
    }
    /// The writes that add an entry. Its number is set here.
    pub async fn append(
        &self,
        db: &dyn Store,
        space: &Space,
        mut entry: Entry,
    ) -> Result<Plan, Error> {
        let selects = vec![
            Keyed::one(head_key(space)).into(),
            Keyed::last(all(space)).into(),
        ];
        let rows = db.read(selects).await?;
        let [head, last] = rows.as_slice() else {
            return Err(Error::Tampered);
        };
        let (version, end) = self.end(head, last)?;
        let sequence = end.sequence + 1;
        entry.sequence = sequence;
        let record = Record {
            entry,
            previous: end.hash,
        };
        let plain = serde_json::to_vec(&record).map_err(|_| Error::Tampered)?;
        let key = sequence.to_string();
        let sealed = self
            .vault
            .seal(AUDIT.name, &[&key], 1, &plain, self.entropy)?;
        let end = End {
            sequence,
            hash: Sha256::digest(&sealed).into(),
        };
        let head = end.seal(&self.vault, version + 1, self.entropy)?;
        Ok(Plan::new()
            .insert(
                Key::new(&AUDIT, space, [sequence]),
                Row::new().set("sealed", sealed),
            )
            .update(head_key(space), version, Row::new().set("sealed", head)))
    }
    /// Entries of `feature` among the `limit` entries after `after`.
    pub async fn read(
        &self,
        db: &dyn Store,
        space: &Space,
        feature: &str,
        after: i64,
        limit: u32,
    ) -> Result<History, Error> {
        let limit = limit.max(1);
        let selects = vec![
            Keyed::one(head_key(space)).into(),
            Keyed::last(all(space)).into(),
            Keyed::after(all(space), after, limit).into(),
        ];
        let rows = db.read(selects).await?;
        let [head, last, page] = rows.as_slice() else {
            return Err(Error::Tampered);
        };
        let (_, end) = self.end(head, last)?;
        let mut entries = Vec::new();
        let (mut at, mut previous) = (after.max(0), None);
        for row in page {
            let (record, hash) = self.record(row).ok_or(Error::Tampered)?;
            if record.entry.sequence != at + 1 || previous.is_some_and(|p| p != record.previous) {
                return Err(Error::Tampered);
            }
            (at, previous) = (at + 1, Some(hash));
            if record.entry.feature == feature {
                entries.push(record.entry);
            }
        }
        // Entries that are missing at the end of the page.
        let full = u32::try_from(page.len()).is_ok_and(|n| n == limit);
        if !full && at < end.sequence {
            return Err(Error::Tampered);
        }
        Ok(History {
            entries,
            next: (at < end.sequence).then_some(at),
        })
    }
}
