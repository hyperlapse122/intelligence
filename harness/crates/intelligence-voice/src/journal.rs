//! Durable one-use grants and webhook state for a single provider account.
use intelligence_database::{
    entities::voice::{kat_calls as calls, kat_owner},
    orm::{
        ColumnTrait, Condition, DatabaseConnection, DbErr, EntityTrait, QueryFilter, Set,
        TransactionTrait,
        sea_query::{Expr, OnConflict},
    },
    sqlite_connection,
};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

const ACTIVE: [&str; 4] = ["queued", "initiated", "ringing", "in-progress"];
const TERMINAL: [&str; 7] = [
    "completed",
    "busy",
    "no-answer",
    "failed",
    "canceled",
    "rejected",
    "expired",
];

pub(crate) fn database_error(error: DbErr) -> sqlx::Error {
    use intelligence_database::orm::RuntimeErr;
    match error {
        DbErr::Conn(RuntimeErr::SqlxError(error))
        | DbErr::Exec(RuntimeErr::SqlxError(error))
        | DbErr::Query(RuntimeErr::SqlxError(error)) => error,
        other => sqlx::Error::Protocol(other.to_string()),
    }
}

#[derive(Debug)]
pub enum Error {
    Database(sqlx::Error),
    Invalid,
    Conflict,
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Database(e)
    }
}
impl From<DbErr> for Error {
    fn from(error: DbErr) -> Self {
        Self::Database(database_error(error))
    }
}
pub struct Journal {
    pub(crate) db: DatabaseConnection,
    account: String,
    caller: String,
}
impl Journal {
    pub async fn open(db: SqlitePool, account: &str, caller: &str) -> Result<Self, Error> {
        let caller = crate::kat::domestic(caller).map_err(|_| Error::Invalid)?;
        if account.is_empty() || account.len() > 128 {
            return Err(Error::Invalid);
        }
        intelligence_database::sqlite(&db).await?;
        let db = sqlite_connection(&db);
        let tx = db.begin().await?;
        kat_owner::Entity::insert(kat_owner::ActiveModel {
            singleton: Set(1),
            account: Set(Some(account.into())),
            caller: Set(Some(caller.clone())),
        })
        .on_conflict(
            OnConflict::column(kat_owner::Column::Singleton)
                .do_nothing()
                .to_owned(),
        )
        .do_nothing()
        .exec_without_returning(&tx)
        .await?;
        let row = kat_owner::Entity::find_by_id(1)
            .one(&tx)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        if row.account.as_deref() != Some(account) || row.caller.as_deref() != Some(&caller) {
            return Err(Error::Conflict);
        }
        tx.commit().await?;
        Ok(Self {
            db,
            account: account.into(),
            caller,
        })
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    pub fn caller(&self) -> &str {
        &self.caller
    }
    pub async fn reserve(&self, operation: &str, target: &str, now: i64) -> Result<(), Error> {
        if operation.len() != 64
            || !operation
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(Error::Invalid);
        }
        let target = crate::kat::domestic(target).map_err(|_| Error::Invalid)?;
        let result = calls::Entity::insert(calls::ActiveModel {
            operation: Set(operation.into()),
            target: Set(target),
            expires: Set(now.checked_add(120).ok_or(Error::Invalid)?),
            ..Default::default()
        })
        .on_conflict(
            OnConflict::column(calls::Column::Operation)
                .do_nothing()
                .to_owned(),
        )
        .do_nothing()
        .exec_without_returning(&self.db)
        .await?;
        if !matches!(
            result,
            intelligence_database::orm::TryInsertResult::Inserted(1)
        ) {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub async fn issue(
        &self,
        operation: &str,
        id: &str,
        token: &str,
        now: i64,
    ) -> Result<(), Error> {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || token.len() != 64
            || !token
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(Error::Invalid);
        }
        let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
        use calls::Column as C;
        let result = calls::Entity::update_many()
            .col_expr(C::GrantHash, Expr::value(hash))
            .col_expr(C::CallId, Expr::value(id))
            .filter(C::Operation.eq(operation))
            .filter(C::GrantHash.is_null())
            .filter(C::Expires.gt(now))
            .filter(
                Condition::any()
                    .add(C::CallId.is_null())
                    .add(C::CallId.eq(id)),
            )
            .filter(C::State.is_in(ACTIVE))
            .exec(&self.db)
            .await?;
        if result.rows_affected != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub async fn claim(
        &self,
        id: &str,
        token: &str,
        account: &str,
        tracks: &[String],
        format: &serde_json::Value,
        now: i64,
    ) -> Result<(), Error> {
        if account != self.account
            || tracks != ["inbound"]
            || *format
                != serde_json::json!({"encoding":"audio/x-mulaw","sampleRate":8000,"channels":1})
        {
            return Err(Error::Invalid);
        }
        let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
        use calls::Column as C;
        let result = calls::Entity::update_many()
            .col_expr(C::Used, Expr::value(1))
            .filter(C::CallId.eq(id))
            .filter(C::GrantHash.eq(hash))
            .filter(C::Used.eq(0))
            .filter(C::Expires.gt(now))
            .filter(C::State.is_in(ACTIVE))
            .exec(&self.db)
            .await?;
        if result.rows_affected != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub async fn observe(
        &self,
        operation: &str,
        id: &str,
        status: &str,
        duration: Option<u64>,
    ) -> Result<(), Error> {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || (!ACTIVE.contains(&status) && !TERMINAL.contains(&status))
            || duration.is_some_and(|n| n > 99_999_999)
        {
            return Err(Error::Invalid);
        }
        let tx = self.db.begin().await?;
        let row = calls::Entity::find_by_id(operation)
            .one(&tx)
            .await?
            .ok_or(Error::Invalid)?;
        if row.call_id.as_deref().is_some_and(|old| old != id) {
            return Err(Error::Conflict);
        }
        let old = ACTIVE.iter().position(|s| *s == row.state);
        let new = ACTIVE.iter().position(|s| *s == status);
        let update = match (old, new) {
            (None, None) if row.state != status => return Err(Error::Conflict),
            (None, Some(_)) => false,
            (Some(a), Some(b)) if b < a => false,
            _ => true,
        };
        if update {
            use calls::Column as C;
            calls::Entity::update_many()
                .col_expr(C::CallId, Expr::value(id))
                .col_expr(C::State, Expr::value(status))
                .col_expr(
                    C::Duration,
                    Expr::value(row.duration.or(duration.map(|n| n as i64))),
                )
                .filter(C::Operation.eq(operation))
                .exec(&tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn terminal(&self, id: &str) -> Result<bool, Error> {
        let call = calls::Entity::find()
            .filter(calls::Column::CallId.eq(id))
            .one(&self.db)
            .await?;
        Ok(call.is_some_and(|call| TERMINAL.contains(&call.state.as_str())))
    }
    pub async fn played(&self, id: &str) -> Result<(), Error> {
        use calls::Column as C;
        calls::Entity::update_many()
            .col_expr(C::Delivered, Expr::value(1))
            .filter(C::CallId.eq(id))
            .filter(C::Used.eq(1))
            .exec(&self.db)
            .await?;
        Ok(())
    }
}
impl Journal {
    /// Verifies the signed callback and atomically stores the carrier result or one-use grant.
    pub async fn webhook(
        &self,
        secret: &[u8],
        origin: &str,
        path: &str,
        body: &[u8],
        signature: &str,
        now: i64,
    ) -> Result<Option<String>, Error> {
        let url = url::Url::parse(origin).map_err(|_| Error::Invalid)?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || body.len() > 16384
        {
            return Err(Error::Invalid);
        }
        let path_parts: Vec<_> = path.split('/').collect();
        if path_parts.len() != 3
            || !path_parts[0].is_empty()
            || !matches!(path_parts[1], "voice" | "status")
            || path_parts[2].len() != 64
            || !path_parts[2]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(Error::Invalid);
        }
        let body = std::str::from_utf8(body).map_err(|_| Error::Invalid)?;
        let pairs: Vec<(String, String)> = body
            .split('&')
            .map(|pair| {
                let (key, value) = pair.split_once('=').ok_or(Error::Invalid)?;
                fn decode(value: &str) -> Result<String, Error> {
                    let mut out = Vec::new();
                    let b = value.as_bytes();
                    let mut i = 0;
                    while i < b.len() {
                        match b[i] {
                            b'+' => {
                                out.push(b' ');
                                i += 1
                            }
                            b'%' => {
                                if i + 2 >= b.len() {
                                    return Err(Error::Invalid);
                                }
                                let n = std::str::from_utf8(&b[i + 1..i + 3])
                                    .map_err(|_| Error::Invalid)?;
                                out.push(u8::from_str_radix(n, 16).map_err(|_| Error::Invalid)?);
                                i += 3
                            }
                            c => {
                                out.push(c);
                                i += 1
                            }
                        }
                    }
                    String::from_utf8(out).map_err(|_| Error::Invalid)
                }
                Ok((decode(key)?, decode(value)?))
            })
            .collect::<Result<_, Error>>()?;
        let form = crate::kat::verify_webhook(secret, origin, path, &pairs, signature)
            .map_err(|_| Error::Invalid)?;
        let field = |key: &str| form.get(key).map(String::as_str).ok_or(Error::Invalid);
        let row = calls::Entity::find_by_id(path_parts[2])
            .one(&self.db)
            .await?
            .ok_or(Error::Invalid)?;
        if field("AccountId")? != self.account
            || crate::kat::domestic(field("From")?).map_err(|_| Error::Invalid)? != self.caller
            || crate::kat::domestic(field("To")?).map_err(|_| Error::Invalid)? != row.target
            || field("Direction")? != "outbound"
            || form.get("ParentCallId").is_some_and(|s| !s.is_empty())
            || form.contains_key("TransferStatus")
        {
            return Err(Error::Invalid);
        }
        let id = field("CallId")?;
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Error::Invalid);
        }
        if path_parts[1] == "status" {
            let stamp = chrono::DateTime::parse_from_rfc3339(field("Timestamp")?)
                .map_err(|_| Error::Invalid)?
                .timestamp();
            if (now as i128 - stamp as i128).abs() > 300 {
                return Err(Error::Invalid);
            }
            let status = field("CallStatus")?;
            let duration = form
                .get("Duration")
                .map(|v| v.parse::<u32>().map_err(|_| Error::Invalid))
                .transpose()?;
            self.observe(path_parts[2], id, status, duration.map(u64::from))
                .await?;
            return Ok(None);
        }
        let mut random = [0u8; 32];
        getrandom::getrandom(&mut random).map_err(|_| Error::Invalid)?;
        let token = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        self.issue(path_parts[2], id, &token, now).await?;
        let host = url.host_str().ok_or(Error::Invalid)?;
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        Ok(Some(format!(
            "<Response><Connect><Stream url=\"wss://{authority}/media/{token}\" track=\"inbound\"/></Connect><Hangup/></Response>"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn grant_is_one_use_and_survives_reopen() {
        let db = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let journal = Journal::open(db.clone(), "account", "07012345678")
            .await
            .unwrap();
        let op = "a".repeat(64);
        let token = "b".repeat(64);
        journal.reserve(&op, "+821012345678", 10).await.unwrap();
        journal.issue(&op, "call", &token, 11).await.unwrap();
        let restored = Journal::open(db, "account", "07012345678").await.unwrap();
        let fmt = serde_json::json!({"encoding":"audio/x-mulaw","sampleRate":8000,"channels":1});
        restored
            .claim("call", &token, "account", &["inbound".into()], &fmt, 12)
            .await
            .unwrap();
        assert!(
            restored
                .claim("call", &token, "account", &["inbound".into()], &fmt, 12)
                .await
                .is_err()
        );
    }
}
