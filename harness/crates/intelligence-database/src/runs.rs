//! Stored runs on both hosts. Each change is one statement that checks the version, the lease and
//! the end of the run, so no lock or connection is held while a model answers.
use crate::{
    entities::run::{
        deleted_runs::{self, Column as D},
        runs::{self, Column as R},
    },
    inbox::Inbox,
    seal::Seal,
};
use intelligence_core::{Command, Run, Status};
use sea_orm::{
    DbBackend,
    prelude::*,
    sea_query::{
        Alias, Cond, InsertStatement, OnConflict, Query, SelectStatement, SimpleExpr,
        UpdateStatement,
    },
};

/// Longer than every call of one step together. A step that takes longer shows as unknown and
/// can still save its result, until somebody decides about the run.
const LEASE_SECONDS: u32 = 300;
/// A run that nobody changes for this long is abandoned.
const KEEP_SECONDS: u32 = 24 * 60 * 60;
/// How long the id of a deleted run stays used.
const KEEP_DELETED_SECONDS: u32 = 30 * KEEP_SECONDS;

pub struct Runs<'a, C> {
    db: &'a C,
    tenant: &'a str,
}

pub struct Saved {
    pub version: i64,
    pub run: Run,
    pub session: Option<String>,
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
        let deleted = Query::select()
            .expr(Expr::val(1))
            .from(deleted_runs::Entity)
            .and_where(D::Tenant.eq(self.tenant))
            .and_where(D::Id.eq(id))
            .to_owned();
        // The literals keep PostgreSQL from reading the numbers of a SELECT list as text.
        let row = Query::select()
            .expr(Expr::val(self.tenant))
            .expr(Expr::val(id))
            .expr(Expr::cust("0"))
            .expr(Expr::val(state))
            .expr(self.after(KEEP_SECONDS))
            .expr(Expr::val(session))
            .cond_where(Expr::exists(deleted).not())
            .to_owned();
        let insert = Query::insert()
            .into_table(runs::Entity)
            .columns([
                R::Tenant,
                R::Id,
                R::Version,
                R::State,
                R::Expires,
                R::Session,
            ])
            .select_from(row)
            .map_err(|error| DbErr::Custom(error.to_string()))?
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
        let mut live = self.live(id);
        live.column(R::Version);
        let backend = self.db.get_database_backend();
        let live = self.db.query_one(backend.build(&live)).await?;
        Ok(live.map_or(Created::Deleted, |_| Created::Exists))
    }

    /// Reads a run. A started step whose host is gone counts as lost here.
    pub async fn load(&self, id: &str, seal: Option<&Seal>) -> Result<Option<Saved>, Unreadable> {
        let now = self.now();
        let mut query = self.live(id);
        query.columns([R::Version, R::State, R::Session]).expr_as(
            Expr::cust(format!(
                "CAST(CASE WHEN lease_until > {now} THEN 1 ELSE 0 END AS bigint)"
            )),
            Alias::new("leased"),
        );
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
        Ok(Some(Saved {
            version,
            run,
            session: row.try_get("", "session")?,
        }))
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

    /// Removes a run and its messages in one statement, also while a step is in flight.
    pub async fn delete(&self, id: &str, version: i64) -> Result<bool, DbErr> {
        let this = Cond::all()
            .add(R::Tenant.eq(self.tenant))
            .add(R::Id.eq(id))
            .add(R::Version.eq(version));
        // First, so that no moment exists in which the id could start again. If the process stops
        // here, the run is still whole.
        bury(self.db, this.clone()).await?;
        let delete = Query::delete()
            .from_table(runs::Entity)
            .cond_where(this)
            .returning_col(R::Version)
            .to_owned();
        Ok(self.version_of(&delete).await?.is_some())
    }

    fn now(&self) -> &'static str {
        now(self.db)
    }
    fn after(&self, seconds: u32) -> SimpleExpr {
        after(self.db, seconds)
    }
    fn live(&self, id: &str) -> SelectStatement {
        Query::select()
            .from(runs::Entity)
            .and_where(R::Tenant.eq(self.tenant))
            .and_where(R::Id.eq(id))
            .and_where(Expr::col(R::Expires).gt(Expr::cust(self.now())))
            .to_owned()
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
            .table(runs::Entity)
            .value(R::Version, next)
            .value(R::State, self.close(id, next, seal, run)?)
            .value(R::Expires, self.after(KEEP_SECONDS))
            .and_where(R::Tenant.eq(self.tenant))
            .and_where(R::Id.eq(id))
            .and_where(R::Version.eq(version))
            .and_where(Expr::col(R::Expires).gt(Expr::cust(self.now())))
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

/// Deletes the abandoned runs of all spaces.
pub async fn expire(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    let over = || Expr::cust(now(db));
    bury(db, Cond::all().add(Expr::col(R::Expires).lte(over()))).await?;
    runs::Entity::delete_many()
        .filter(Expr::col(R::Expires).lte(over()))
        .exec(db)
        .await?;
    deleted_runs::Entity::delete_many()
        .filter(Expr::col(D::Expires).lte(over()))
        .exec(db)
        .await?;
    Ok(())
}

/// Marks the ids of the given runs as used.
async fn bury(db: &impl ConnectionTrait, these: Cond) -> Result<(), DbErr> {
    let ids = Query::select()
        .columns([R::Tenant, R::Id])
        .expr(after(db, KEEP_DELETED_SECONDS))
        .from(runs::Entity)
        .cond_where(these)
        .to_owned();
    let insert: InsertStatement = Query::insert()
        .into_table(deleted_runs::Entity)
        .columns([D::Tenant, D::Id, D::Expires])
        .select_from(ids)
        .map_err(|error| DbErr::Custom(error.to_string()))?
        .on_conflict(
            OnConflict::columns([D::Tenant, D::Id])
                .update_column(D::Expires)
                .to_owned(),
        )
        .to_owned();
    db.execute(db.get_database_backend().build(&insert)).await?;
    Ok(())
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
