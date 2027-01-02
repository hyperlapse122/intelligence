//! Stored jobs, and the system tasks they open.
//!
//! A system task gets its rights from a claimed job row. A queue message carries none: it may only
//! tell a host to look for due jobs.
use crate::{
    Access, Error, Sealed, Store,
    access::Principal,
    tables::{PERSON, POLICY, TEAM},
};
use platform_store::{
    Column, Feature, Guard, Index, Key, Keyed, Kind, Plan, Row, Select, Space, StoreError, Table,
    Value, staged::Collection,
};

/// A named task and everything it may touch. Declare it and what it names as `static`: rights are
/// registered by address, and a `const` may have another one at every use. Another definition with
/// the same table name has no rights.
#[derive(Debug)]
pub struct Task {
    pub name: &'static str,
    pub tables: &'static [&'static Table],
    /// Only a publisher writes their tables. The task may read the heads and stages and use them
    /// in guards, so do not name them in `tables`.
    pub collections: &'static [&'static Collection],
}

/// The version of a job is its fence. No plan can touch this table.
pub const JOB: Table = Table {
    indexes: &[Index {
        name: "job_due",
        columns: &["task", "due_at"],
        present: None,
    }],
    ..Table::new(
        "job",
        &[Column::new("id", Kind::Text)],
        &[
            Column::new("task", Kind::Text),
            Column::new("due_at", Kind::Time),
            Column::new("holder", Kind::Text),
            Column::new("lease_until", Kind::Deadline),
        ],
        &[],
        &[],
    )
};
static JOBS: Table = JOB;

/// Adds a job that is due in `seconds`, unless it exists. For hosts, which know their own tasks.
pub async fn ensure(
    db: &dyn Store,
    space: &Space,
    id: &str,
    task: &'static Task,
    seconds: u32,
) -> Result<(), Error> {
    let row = Row::new()
        .set("task", task.name)
        .set("due_at", Value::InSeconds(seconds))
        .set("holder", "")
        .set("lease_until", Value::InSeconds(0));
    let plan = Plan::new().insert(Key::new(&JOBS, space, [id]), row);
    match db.commit(Sealed::new(Vec::new(), plan)).await {
        Ok(()) | Err(StoreError::Conflict("absent")) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Deletes a job. A worker that still runs it cannot commit any more.
pub async fn cancel(db: &dyn Store, space: &Space, id: &str) -> Result<(), Error> {
    let key = Key::new(&JOBS, space, [id]);
    let rows = db.read(vec![Keyed::one(key.clone()).into()]).await?;
    let Some(row) = rows.iter().flatten().next() else {
        return Ok(());
    };
    let plan = Plan::new().delete(key, row.version()?);
    Ok(db.commit(Sealed::new(Vec::new(), plan)).await?)
}

/// A job that this worker holds until its lease ends.
#[derive(Debug)]
pub struct Job {
    pub task: &'static Task,
    pub space: Space,
    pub id: String,
    lease: Guard,
}
impl Job {
    /// Opens the task in the space of the job, for one feature.
    pub fn open<'a>(&self, db: &'a dyn Store, feature: Feature) -> Access<'a> {
        let who = Principal::System {
            task: self.task,
            job: self.lease.clone(),
        };
        Access::new(db, who, self.space.clone(), feature)
    }

    /// Opens the source that this job refreshes, for the person or team that owns the space. The
    /// row of `connector` whose id is the id of this job is the grant to read the provider. It stops
    /// when the owner, the feature or the connector changes, and does not depend on who added it.
    pub async fn open_source<'a>(
        &self,
        db: &'a dyn Store,
        connector: &'static Table,
        feature: Feature,
    ) -> Result<Access<'a>, Error> {
        if !self.task.tables.iter().any(|t| std::ptr::eq(*t, connector)) {
            return Err(Error::Forbidden("table"));
        }
        let id = self.space.as_str();
        let keys = [
            Key::new(&PERSON, &self.space, [id]),
            Key::new(&TEAM, &self.space, [id]),
            Key::new(&POLICY, &self.space, [feature.0]),
            Key::new(connector, &self.space, [self.id.as_str()]),
        ];
        let selects = keys.iter().map(|key| Keyed::one(key.clone()).into());
        let rows = db.read(selects.collect()).await?;
        let mut guards = Vec::new();
        for (key, rows) in keys.into_iter().zip(&rows) {
            let Some(row) = rows.first() else { continue };
            let on = match key.table.name {
                "person" => row.int("active")? == 1,
                "policy" => row.int("allowed")? == 1,
                _ => true,
            };
            if on {
                guards.push(Guard::Version(key, row.version()?));
            }
        }
        // One owner, the feature and the connector.
        if guards.len() != 3 {
            return Err(Error::Forbidden("source"));
        }
        let who = Principal::Source {
            task: self.task,
            job: self.lease.clone(),
            guards,
        };
        Ok(Access::new(db, who, self.space.clone(), feature))
    }
}

/// Claims due jobs of `tasks` for `seconds`. `holder` names this run of the worker and nobody else.
/// Only database time decides what is due and which lease is over.
pub async fn claim(
    db: &dyn Store,
    tasks: &[&'static Task],
    holder: &str,
    seconds: u32,
    limit: u32,
) -> Result<Vec<Job>, Error> {
    // Jobs of other tasks would use up the limit and hide the ones of this worker.
    let due = Select::Due {
        table: &JOBS,
        of: "task",
        among: tasks.iter().map(|task| task.name.into()).collect(),
        time: "due_at",
        lease: "lease_until",
        limit,
    };
    let mut claimed = Vec::new();
    for row in db.read(vec![due]).await?.iter().flatten() {
        let Some(task) = tasks.iter().find(|t| row.text("task") == Ok(t.name)) else {
            continue;
        };
        let (space, id) = (Space::new(row.text("space")?), row.text("id")?);
        let (key, version) = (Key::new(&JOBS, &space, [id]), row.version()?);
        let plan = Plan::new()
            .guard(Guard::Expired(key.clone(), "due_at"))
            .guard(Guard::Expired(key.clone(), "lease_until"))
            .update(
                key.clone(),
                version,
                Row::new()
                    .set("holder", holder)
                    .set("lease_until", Value::InSeconds(seconds)),
            );
        match db.commit(Sealed::new(Vec::new(), plan)).await {
            Ok(()) => claimed.push(Job {
                task,
                id: id.into(),
                space,
                lease: Guard::Lease {
                    key,
                    holder: holder.into(),
                    fence: version + 1,
                },
            }),
            // Another worker was faster, or the lease of a lost claim runs out by itself.
            Err(StoreError::Conflict(_) | StoreError::Unknown) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(claimed)
}
