//! Signed result evidence. This module performs no reservations.
use crate::journal::Journal;
use hmac::{Hmac, Mac};
use intelligence_database::{
    entities::voice::{booking_evidence as evidence, kat_calls},
    orm::{
        ColumnTrait, DbErr, EntityTrait, QueryFilter, Set, TransactionTrait,
        sea_query::{Expr, OnConflict},
    },
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub enum Error {
    Invalid,
    Conflict,
    Database(sqlx::Error),
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Database(e)
    }
}
impl From<DbErr> for Error {
    fn from(error: DbErr) -> Self {
        Self::Database(crate::journal::database_error(error))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    issuer: String,
    account: String,
    call: String,
    status: String,
    revision: i64,
    issued: i64,
    expires: i64,
    reference: String,
}
fn mac(secret: &[u8], payload: &[u8]) -> Result<Vec<u8>, Error> {
    let mut m = Hmac::<Sha256>::new_from_slice(secret).map_err(|_| Error::Invalid)?;
    m.update(payload);
    Ok(m.finalize().into_bytes().to_vec())
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn id(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
pub struct Evidence<'a> {
    journal: &'a Journal,
    issuer: String,
    secret: Vec<u8>,
}
impl<'a> Evidence<'a> {
    pub async fn new(journal: &'a Journal, issuer: &str, secret: &[u8]) -> Result<Self, Error> {
        if !id(issuer, 64) || secret.len() < 32 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            journal,
            issuer: issuer.into(),
            secret: secret.into(),
        })
    }
    pub async fn accept(
        &self,
        operation: &str,
        payload: &[u8],
        signature: &str,
        now: i64,
    ) -> Result<String, Error> {
        use subtle::ConstantTimeEq;
        if payload.is_empty()
            || payload.len() > 4096
            || signature.len() != 64
            || !bool::from(
                hex(&mac(&self.secret, payload)?)
                    .as_bytes()
                    .ct_eq(signature.as_bytes()),
            )
        {
            return Err(Error::Invalid);
        }
        let event: Event = serde_json::from_slice(payload).map_err(|_| Error::Invalid)?;
        if event.issuer != self.issuer
            || event.account != self.journal.account()
            || !id(&event.call, 128)
            || !matches!(event.status.as_str(), "offered" | "confirmed" | "cancelled")
            || event.revision <= 0
            || event.issued < now.saturating_sub(300)
            || event.issued > now
            || event.expires <= now
            || event.expires > event.issued.saturating_add(86400)
            || !id(&event.reference, 128)
        {
            return Err(Error::Invalid);
        }
        let reference = hex(&mac(
            &self.secret,
            format!("booking-ref:{}", event.reference).as_bytes(),
        )?);
        let fingerprint = hex(&Sha256::digest(payload));
        let tx = self.journal.db.begin().await?;
        let call = kat_calls::Entity::find_by_id(operation)
            .one(&tx)
            .await?
            .ok_or(Error::Invalid)?;
        if call.state != "completed" || call.call_id.as_deref() != Some(&event.call) {
            return Err(Error::Invalid);
        }
        use evidence::Column as C;
        if let Some(old) = evidence::Entity::find_by_id(operation).one(&tx).await? {
            if old.issuer != self.issuer
                || old.expires <= now
                || old.reference.as_deref() != Some(&reference)
            {
                return Err(Error::Conflict);
            }
            if old.fingerprint.as_deref() == Some(&fingerprint) {
                return Ok(old.status);
            }
            if event.revision <= old.revision
                || old.status == "cancelled"
                || (old.status == "confirmed" && event.status != "cancelled")
                || event.expires > old.expires
            {
                return Err(Error::Conflict);
            }
        }
        evidence::Entity::insert(evidence::ActiveModel {
            operation: Set(operation.into()),
            issuer: Set(self.issuer.clone()),
            revision: Set(event.revision),
            status: Set(event.status.clone()),
            expires: Set(event.expires),
            reference: Set(Some(reference)),
            fingerprint: Set(Some(fingerprint)),
        })
        .on_conflict(
            OnConflict::column(C::Operation)
                .update_columns([
                    C::Issuer,
                    C::Revision,
                    C::Status,
                    C::Expires,
                    C::Reference,
                    C::Fingerprint,
                ])
                .to_owned(),
        )
        .exec_without_returning(&tx)
        .await?;
        tx.commit().await?;
        Ok(event.status)
    }
    pub async fn status(&self, operation: &str, now: i64) -> Result<String, Error> {
        self.purge(now).await?;
        Ok(evidence::Entity::find_by_id(operation)
            .filter(evidence::Column::Issuer.eq(&self.issuer))
            .one(&self.journal.db)
            .await?
            .map(|row| row.status)
            .unwrap_or_else(|| "unverified".into()))
    }
    pub async fn purge(&self, now: i64) -> Result<(), Error> {
        use evidence::Column as C;
        evidence::Entity::update_many()
            .col_expr(C::Status, Expr::value("redacted"))
            .col_expr(C::Expires, Expr::value(0))
            .col_expr(C::Reference, Expr::value(None::<String>))
            .col_expr(C::Fingerprint, Expr::value(None::<String>))
            .filter(C::Expires.lte(now))
            .exec(&self.journal.db)
            .await?;
        Ok(())
    }
}
