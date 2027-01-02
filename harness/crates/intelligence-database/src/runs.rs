//! Stored runs on both hosts. Each change is one statement that checks the version, the lease and
//! the end of the run, so no lock or connection is held while a model answers.
use crate::{
    entities::{
        inbox,
        run::{Column as R, Entity},
    },
    inbox::Inbox,
    seal::Seal,
};
use intelligence_core::{Command, Run, Status};
use sea_orm::{
    DbBackend,
    prelude::*,
    sea_query::{Alias, Cond, OnConflict, Query, SimpleExpr, UpdateStatement},
};

/// Longer than every call of one step together. A step that takes longer shows as unknown and
/// can still save its result, until somebody decides about the run.
const LEASE_SECONDS: u32 = 300;
/// A run that nobody changes for this long is abandoned.
const KEEP_SECONDS: u32 = 24 * 60 * 60;
/// How long the id of a run that is over stays used.
const KEEP_USED_SECONDS: u32 = 30 * KEEP_SECONDS;

pub struct Runs<'a, C> {
    db: &'a C,
    tenant: &'a str,
}

pub struct Saved {
    pub version: i64,
    pub run: Run,
}

/// The right to save the result of one started step. It holds the version that the start gave the
/// run, and every later change raises it.
pub struct Claim(i64);

#[derive(Debug, PartialEq, Eq)]
pub enum Created {
    New,
    Exists,
    /// A run with this id was deleted or expired.
    Deleted,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Removed {
    Run,
    /// The turn of this conversation still holds content of the run.
    Turn {
        session: String,
    },
    /// The run has another version, and nothing was changed.
    Changed,
    Missing,
}

#[derive(Debug)]
pub enum Unreadable {
    /// The run has another key, or a key was sent for a background run or none for a sealed one.
    Key,
    Storage(DbErr),
}
impl From<DbErr> for Unreadable {
    fn from(error: DbErr) -> Self {
        Self::Storage(error)
    }
}

impl<'a, C: ConnectionTrait> Runs<'a, C> {
    pub(crate) fn new(db: &'a C, tenant: &'a str) -> Self {
        Self { db, tenant }
    }
    pub fn of(db: &'a C, access: &'a crate::access::Access) -> Self {
        Self::new(db, access.space())
    }
    pub fn inbox(&self) -> Inbox<'_, C> {
        Inbox {
            db: self.db,
            tenant: self.tenant,
        }
    }

    /// Without `seal` the run is readable in the database. Only background runs may be.
    pub async fn create(
        &self,
        id: &str,
        seal: Option<&Seal>,
        run: &Run,
        session: Option<&str>,
    ) -> Result<Created, DbErr> {
        let state = self.close(id, 0, seal, run)?;
        let insert = Query::insert()
            .into_table(Entity)
            .columns([
                R::Tenant,
                R::Id,
                R::Version,
                R::State,
                R::Expires,
                R::Session,
            ])
            .values_panic([
                self.tenant.into(),
                id.into(),
                0_i64.into(),
                state.into(),
                self.after(KEEP_SECONDS),
                session.into(),
            ])
            .on_conflict(
                OnConflict::columns([R::Tenant, R::Id])
                    .do_nothing()
                    .to_owned(),
            )
            .returning_col(R::Version)
            .to_owned();
        if self.version_of(&insert).await?.is_some() {
            return Ok(Created::New);
        }
        Ok(match self.is_open(id).await? {
            true => Created::Exists,
            false => Created::Deleted,
        })
    }

    /// Reads a run. A started step whose host is gone counts as lost here.
    pub async fn load(&self, id: &str, seal: Option<&Seal>) -> Result<Option<Saved>, Unreadable> {
        let now = self.now();
        let query = Query::select()
            .columns([R::Version, R::State])
            .expr_as(
                Expr::cust(format!(
                    "CAST(CASE WHEN lease_until > {now} THEN 1 ELSE 0 END AS bigint)"
                )),
                Alias::new("leased"),
            )
            .from(Entity)
            .cond_where(self.open(id))
            .to_owned();
        let backend = self.db.get_database_backend();
        let Some(row) = self.db.query_one(backend.build(&query)).await? else {
            return Ok(None);
        };
        let version: i64 = row.try_get("", "version")?;
        let state: String = row.try_get("", "state")?;
        // Sealed content is base64url and never starts with a brace.
        let state = match (seal, state.starts_with('{')) {
            (Some(seal), false) => seal
                .open(&[self.tenant, "run", id, &version.to_string()], &state)
                .ok_or(Unreadable::Key)?,
            (None, true) => state,
            _ => return Err(Unreadable::Key),
        };
        let invalid = |_| DbErr::Type("Invalid run state".into());
        let mut run: Run = serde_json::from_str(&state).map_err(invalid)?;
        if matches!(run.status, Status::Running) && row.try_get::<i64>("", "leased")? == 0 {
            run.apply(Command::Lose).map_err(DbErr::Type)?;
        }
        Ok(Some(Saved { version, run }))
    }

    /// Saves a change of a run that still has `version` and that no host works on.
    pub async fn edit(
        &self,
        id: &str,
        version: i64,
        seal: Option<&Seal>,
        run: &Run,
    ) -> Result<Option<i64>, DbErr> {
        let mut change = self.change(id, version, seal, run)?;
        change
            .value(R::LeaseUntil, Option::<i64>::None)
            .cond_where(self.free());
        self.version_of(&change).await
    }

    /// Takes the pending step of a run, before anything is sent for it.
    pub async fn claim(
        &self,
        id: &str,
        version: i64,
        seal: Option<&Seal>,
        run: &Run,
    ) -> Result<Option<Claim>, DbErr> {
        let mut change = self.change(id, version, seal, &run.started())?;
        change
            .value(R::LeaseUntil, self.after(LEASE_SECONDS))
            .cond_where(self.free());
        Ok(self.version_of(&change).await?.map(Claim))
    }

    /// Saves the result of a claimed step. `None` means that the run was deleted or that somebody
    /// gave the step up in the meantime.
    pub async fn complete(
        &self,
        id: &str,
        claim: &Claim,
        seal: Option<&Seal>,
        run: &Run,
    ) -> Result<Option<i64>, DbErr> {
        let mut change = self.change(id, claim.0, seal, run)?;
        change.value(R::LeaseUntil, Option::<i64>::None);
        self.version_of(&change).await
    }

    /// Ends a run with one statement, also while a step is in flight, and then removes its messages.
    /// A repeated call finishes one that stopped in between.
    pub async fn delete(&self, id: &str, version: i64) -> Result<Removed, DbErr> {
        let expired = Expr::col(R::Expires).lte(Expr::cust(self.now()));
        let allowed = Cond::any().add(R::Version.eq(version)).add(expired);
        let mut end = end(self.db, self.unerased(id).add(allowed));
        let ended = self.version_of(end.returning_col(R::Version)).await?;
        if ended.is_none() && self.is_open(id).await? {
            return Ok(Removed::Changed);
        }
        inbox::Entity::delete_many()
            .filter(inbox::Column::Tenant.eq(self.tenant))
            .filter(inbox::Column::RunId.eq(id))
            .exec(self.db)
            .await?;
        let row = Entity::find_by_id((self.tenant.to_owned(), id.to_owned()))
            .one(self.db)
            .await?;
        Ok(match (row.and_then(|row| row.session), ended) {
            (Some(session), _) => Removed::Turn { session },
            (None, Some(_)) => Removed::Run,
            (None, None) => Removed::Missing,
        })
    }

    /// Keeps a run for its full time. `false` means that it is over.
    pub(crate) async fn renew(&self, id: &str) -> Result<bool, DbErr> {
        let renew = Query::update()
            .table(Entity)
            .value(R::Expires, self.after(KEEP_SECONDS))
            .cond_where(self.open(id))
            .returning_col(R::Version)
            .to_owned();
        Ok(self.version_of(&renew).await?.is_some())
    }

    /// The row of a run that is not over. Every change of a run requires it.
    pub(crate) fn open(&self, id: &str) -> Cond {
        self.unerased(id)
            .add(Expr::col(R::Expires).gt(Expr::cust(self.now())))
    }
    fn unerased(&self, id: &str) -> Cond {
        Cond::all()
            .add(R::Tenant.eq(self.tenant))
            .add(R::Id.eq(id))
            .add(R::State.is_not_null())
    }
    pub(crate) async fn is_open(&self, id: &str) -> Result<bool, DbErr> {
        let open = Query::select()
            .column(R::Version)
            .from(Entity)
            .cond_where(self.open(id))
            .to_owned();
        Ok(self.version_of(&open).await?.is_some())
    }
    fn now(&self) -> &'static str {
        now(self.db)
    }
    fn after(&self, seconds: u32) -> SimpleExpr {
        after(self.db, seconds)
    }
    fn free(&self) -> Cond {
        Cond::any()
            .add(R::LeaseUntil.is_null())
            .add(Expr::col(R::LeaseUntil).lte(Expr::cust(self.now())))
    }
    fn change(
        &self,
        id: &str,
        version: i64,
        seal: Option<&Seal>,
        run: &Run,
    ) -> Result<UpdateStatement, DbErr> {
        let next = version
            .checked_add(1)
            .ok_or_else(|| DbErr::Custom("Run version overflow".into()))?;
        Ok(Query::update()
            .table(Entity)
            .value(R::Version, next)
            .value(R::State, self.close(id, next, seal, run)?)
            .value(R::Expires, self.after(KEEP_SECONDS))
            .cond_where(self.open(id).add(R::Version.eq(version)))
            .returning_col(R::Version)
            .to_owned())
    }
    fn close(
        &self,
        id: &str,
        version: i64,
        seal: Option<&Seal>,
        run: &Run,
    ) -> Result<String, DbErr> {
        let custom = |error: &dyn std::fmt::Display| DbErr::Custom(error.to_string());
        let state = serde_json::to_string(run).map_err(|error| custom(&error))?;
        let Some(seal) = seal else {
            return Ok(state);
        };
        seal.close(&[self.tenant, "run", id, &version.to_string()], &state)
            .map_err(|error| custom(&error))
    }
    async fn version_of(
        &self,
        query: &impl sea_orm::StatementBuilder,
    ) -> Result<Option<i64>, DbErr> {
        self.db
            .query_one(self.db.get_database_backend().build(query))
            .await?
            .map(|row| row.try_get("", "version"))
            .transpose()
    }
}

/// Ends the abandoned runs of all spaces and forgets the ids that were used long ago.
pub async fn expire(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    let over = || Expr::col(R::Expires).lte(Expr::cust(now(db)));
    let build = db.get_database_backend();
    let abandoned = Cond::all().add(R::State.is_not_null()).add(over());
    db.execute(build.build(&end(db, abandoned))).await?;
    let ended = Query::select()
        .expr(Expr::val(1))
        .from(Entity)
        .and_where(Expr::col((Entity, R::Tenant)).equals((inbox::Entity, inbox::Column::Tenant)))
        .and_where(Expr::col((Entity, R::Id)).equals((inbox::Entity, inbox::Column::RunId)))
        .and_where(R::State.is_null())
        .to_owned();
    inbox::Entity::delete_many()
        .filter(Expr::exists(ended))
        .exec(db)
        .await?;
    Entity::delete_many()
        .filter(R::State.is_null())
        .filter(over())
        .exec(db)
        .await?;
    Ok(())
}

/// Erases the content of runs. The rows stay, so that their ids cannot start again.
fn end(db: &impl ConnectionTrait, these: Cond) -> UpdateStatement {
    Query::update()
        .table(Entity)
        .value(R::State, Option::<String>::None)
        .value(R::Expires, after(db, KEEP_USED_SECONDS))
        .cond_where(these)
        .to_owned()
}

/// The database clock, because the clocks of several hosts differ.
fn now(db: &impl ConnectionTrait) -> &'static str {
    match db.get_database_backend() {
        DbBackend::Postgres => "CAST(extract(epoch FROM now()) AS bigint)",
        _ => "unixepoch()",
    }
}
fn after(db: &impl ConnectionTrait, seconds: u32) -> SimpleExpr {
    Expr::cust(format!("{} + {seconds}", now(db)))
}

#[cfg(all(test, feature = "d1", feature = "sqlite"))]
mod tests;
