use crate::{Entry, History, Id, Rows, Sealed, Store, audit::Ledger, jobs::Task};
use platform_store::{
    Column, Feature, Guard, Key, Keyed, Kind, Op, Plan, Row, RowRule, Select, Space, StoreError,
    Table, Value,
    staged::{self, Collection, SetMove, What},
};
use platform_vault::VaultError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The space, feature, table or row is outside this access, or the right ended before the
    /// commit. Nothing was written.
    Forbidden(&'static str),
    /// The generation is gone. The reader starts again at the current one.
    Reset,
    /// The chunks of the item are not the ones that it declares.
    Incomplete,
    /// This request id was used for another request.
    RequestReused,
    /// The source of randomness failed. Nothing was written.
    Random,
    /// There is no valid proof of who asks. A new sign-in may help. The reason is for the log of
    /// the host and holds nothing from the request.
    SignIn(&'static str),
    /// Too many attempts or requests in this minute.
    Limited,
    /// The issuer did not answer, or not as expected.
    Issuer(&'static str),
    /// The audit chain was changed from outside.
    Tampered,
    /// The deployment is not set up correctly.
    Settings(&'static str),
    /// A stored value does not open with the deployment keys.
    Vault(VaultError),
    Store(StoreError),
}
impl From<VaultError> for Error {
    fn from(error: VaultError) -> Self {
        match error {
            VaultError::Random => Self::Random,
            other => Self::Vault(other),
        }
    }
}
impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Conflict("access") => Self::Forbidden("access"),
            other => Self::Store(other),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Forbidden(what) => write!(f, "not allowed: {what}"),
            Self::Reset => f.write_str("the generation is gone"),
            Self::Incomplete => f.write_str("the stored item is not complete"),
            Self::RequestReused => f.write_str("the request id belongs to another request"),
            Self::Random => f.write_str("no randomness available"),
            Self::SignIn(why) => write!(f, "sign in again: {why}"),
            Self::Limited => f.write_str("too many attempts, wait a minute"),
            Self::Issuer(what) => write!(f, "the issuer did not answer as expected: {what}"),
            Self::Tampered => f.write_str("the audit chain was changed"),
            Self::Settings(why) => write!(f, "wrong settings: {why}"),
            Self::Vault(error) => error.fmt(f),
            Self::Store(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for Error {}

/// One row per committed request. It proves that the commit happened and nothing else: it is no
/// permission to send something to a provider again.
pub const RECEIPT: Table = Table::new(
    "receipt",
    &[
        Column::new("actor", Kind::Text),
        Column::new("request", Kind::Text),
    ],
    &[
        Column::new("digest", Kind::Text),
        Column::new("at", Kind::Time),
        // That a publication made visible.
        Column::nullable("generation", Kind::Int),
    ],
    &[],
    &[],
);
static RECEIPTS: Table = RECEIPT;

/// How a commit behaves when its reply is lost.
#[derive(Clone, Debug)]
pub enum Intent {
    /// A request with an id from its sender and a digest of its content. It takes effect once, and
    /// a repetition returns the receipt. `action` names it in the audit of a person.
    Request {
        id: String,
        digest: String,
        action: &'static str,
    },
    /// A step that its own guards make safe to repeat. Not for a person: whatever a person changes
    /// for others to see has a receipt and an audit entry.
    Step,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// An earlier delivery of this request was committed.
    pub replayed: bool,
}

/// Who acts, with what this principal adds to each commit.
pub(crate) enum Principal<'a> {
    /// Someone who signed in, with the guards for person, membership, policy and credential.
    Person {
        id: Id,
        guards: Vec<Guard>,
        app: &'static Task,
        ledger: Ledger<'a>,
    },
    /// A job that refreshes one source, with the guards for the owner and the connector.
    Source {
        task: &'static Task,
        job: Guard,
        guards: Vec<Guard>,
    },
    /// A task of the system, opened from its claimed job row.
    System { task: &'static Task, job: Guard },
}

/// One principal in one space with one feature.
pub struct Access<'a> {
    db: &'a dyn Store,
    who: Principal<'a>,
    space: Space,
    feature: Feature,
}
impl<'a> Access<'a> {
    pub(crate) fn new(
        db: &'a dyn Store,
        who: Principal<'a>,
        space: Space,
        feature: Feature,
    ) -> Self {
        Self {
            db,
            who,
            space,
            feature,
        }
    }
    pub fn space(&self) -> &Space {
        &self.space
    }
    fn actor(&self) -> String {
        match &self.who {
            Principal::Person { id, .. } => format!("person:{}", id.as_str()),
            Principal::Source { task, .. } => format!("source:{}", task.name),
            Principal::System { task, .. } => format!("system:{}", task.name),
        }
    }
    /// What this principal may touch.
    fn rights(&self) -> &'static Task {
        match &self.who {
            Principal::Person { app, .. } => app,
            Principal::Source { task, .. } | Principal::System { task, .. } => task,
        }
    }
    /// The lease of the job, which a person does not have.
    fn job(&self) -> Option<&Guard> {
        match &self.who {
            Principal::Person { .. } => None,
            Principal::Source { job, .. } | Principal::System { job, .. } => Some(job),
        }
    }
    /// Checked inside each commit, so a right that ends after the read stops the write.
    fn guards(&self) -> Vec<Guard> {
        let more = match &self.who {
            Principal::Person { guards, .. } | Principal::Source { guards, .. } => {
                guards.as_slice()
            }
            Principal::System { .. } => &[],
        };
        self.job().into_iter().chain(more).cloned().collect()
    }

    fn check_space(&self, space: &Space) -> Result<(), Error> {
        if *space == self.space {
            Ok(())
        } else {
            Err(Error::Forbidden("space"))
        }
    }
    fn check_feature(&self, table: &Table, write: bool) -> Result<(), Error> {
        let features = if write { table.write } else { table.read };
        if features.contains(&self.feature) {
            Ok(())
        } else {
            Err(Error::Forbidden("feature"))
        }
    }
    /// The features and the row rule come from the definition that the caller passes, so only a
    /// registered definition counts. Its name alone says nothing.
    fn check(&self, table: &Table, space: &Space, write: bool) -> Result<(), Error> {
        self.check_space(space)?;
        self.check_feature(table, write)?;
        let task = self.rights();
        let mut heads = task.collections.iter().flat_map(|c| [c.head, c.stage]);
        let registered = task.tables.iter().any(|t| std::ptr::eq(*t, table))
            || !write && heads.any(|t| std::ptr::eq(t, table));
        if registered {
            Ok(())
        } else {
            Err(Error::Forbidden("table"))
        }
    }
    /// A table with access lists is never read without naming the person.
    fn check_reader(&self, table: &Table, reader: Option<&str>) -> Result<(), Error> {
        match (&table.rule, reader) {
            (RowRule::Readers { .. }, None) => Err(Error::Forbidden("reader")),
            (_, Some(reader)) => self.check_self(reader),
            (_, None) => Ok(()),
        }
    }
    /// A person reads as nobody else, whatever the caller asks for.
    fn check_self(&self, reader: &str) -> Result<(), Error> {
        match &self.who {
            Principal::Person { id, .. } if id.as_str() != reader => {
                Err(Error::Forbidden("reader"))
            }
            _ => Ok(()),
        }
    }
    /// The collection as a whole, so nobody can join the items of one with the chunks of another.
    fn check_collection(
        &self,
        collection: &Collection,
        space: &Space,
        write: bool,
    ) -> Result<(), Error> {
        self.check_space(space)?;
        let c = collection;
        for table in [c.head, c.stage, c.item, c.chunk] {
            self.check_feature(table, write)?;
        }
        if self
            .rights()
            .collections
            .iter()
            .any(|t| std::ptr::eq(*t, c))
        {
            Ok(())
        } else {
            Err(Error::Forbidden("table"))
        }
    }
    /// An existing row with an access list is used only together with a check of that list.
    fn check_listed(plan: &Plan, key: &Key) -> Result<(), Error> {
        let proof = |g: &Guard| matches!(g, Guard::Reader(k, _) if std::ptr::eq(k.table, key.table) && k.parts == key.parts);
        match key.table.rule {
            RowRule::Readers { .. } if !plan.guards.iter().any(proof) => {
                Err(Error::Forbidden("reader"))
            }
            _ => Ok(()),
        }
    }
    fn check_guards(&self, plan: &Plan) -> Result<(), Error> {
        for guard in &plan.guards {
            let key = guard.key();
            self.check(key.table, &key.space, false)?;
            Self::check_listed(plan, key)?;
            if let Guard::Reader(_, person) = guard {
                self.check_self(person)?;
            }
        }
        Ok(())
    }
    fn check_plan(&self, plan: &Plan) -> Result<(), Error> {
        self.check_guards(plan)?;
        for op in &plan.ops {
            match op {
                Op::Insert(key, _) | Op::Count { key, .. } => {
                    self.check(key.table, &key.space, true)?
                }
                Op::Update(key, ..) | Op::Delete(key, _) => {
                    self.check(key.table, &key.space, true)?;
                    Self::check_listed(plan, key)?;
                }
            }
        }
        Ok(())
    }

    /// Rows of versioned tables, in one snapshot.
    pub async fn read(&self, selects: Vec<Keyed>) -> Result<Rows, Error> {
        for select in &selects {
            self.check(select.key.table, &select.key.space, false)?;
            self.check_reader(select.key.table, select.reader.as_deref())?;
        }
        let selects = selects.into_iter().map(Select::from).collect();
        Ok(self.db.read(selects).await?)
    }
    pub async fn one(&self, select: Keyed) -> Result<Option<Row>, Error> {
        let mut rows = self.read(vec![select]).await?;
        Ok(rows.pop().and_then(|rows| rows.into_iter().next()))
    }
    /// Rows of a staged collection. The page and the head come from one snapshot, so a generation
    /// that is unpublished or collected gives [`Error::Reset`] and never a short page. So does a
    /// feed that runs backwards. Chunks that an item declares and does not have give
    /// [`Error::Incomplete`].
    pub async fn staged(&self, query: staged::Query) -> Result<Vec<Row>, Error> {
        let c = query.collection;
        let Some((oldest, newest)) = query.what.pinned() else {
            if let Principal::Person { .. } = self.who {
                self.check_reader(c.item, query.reader.as_deref())?;
            }
            return self.unpublished(query).await;
        };
        self.check_collection(c, &query.space, false)?;
        self.check_reader(c.item, query.reader.as_deref())?;
        let head =
            Keyed::one(c.head_key(&query.space, &query.source)).only(&["generation", "floor"]);
        let chunks = match query.what {
            What::Chunks { from, limit, .. } => Some((from, limit)),
            _ => None,
        };
        let rows = self
            .db
            .read(vec![head.into(), Select::Staged(query)])
            .await?;
        let [head, page] = <[Vec<Row>; 2]>::try_from(rows)
            .map_err(|_| StoreError::Invalid("a read returns one list per select"))?;
        let head = head.first().ok_or(Error::Reset)?;
        if oldest < head.int("floor")? || newest > head.int("generation")? || oldest > newest {
            return Err(Error::Reset);
        }
        match chunks {
            Some((from, limit)) => whole(page, from, limit),
            None => Ok(page),
        }
    }

    /// Staged, marked or dead rows. Without a reader in the query only for [`crate::Publisher`],
    /// which has to delete them and tells nobody their keys, and for jobs.
    pub(crate) async fn unpublished(&self, query: staged::Query) -> Result<Vec<Row>, Error> {
        self.check_collection(query.collection, &query.space, true)?;
        let mut rows = self.db.read(vec![Select::Staged(query)]).await?;
        Ok(rows.pop().unwrap_or_default())
    }

    /// Commits a step of a publisher that no reader can see. Only this crate can, so nobody reaches
    /// staged rows without the guards of [`crate::Publisher`]. The writes are the publisher's own,
    /// the guards may come from the app.
    pub(crate) async fn commit_staged(
        &self,
        collection: &Collection,
        plan: Plan,
        step: Option<SetMove>,
    ) -> Result<(), Error> {
        self.check_collection(collection, &self.space, true)?;
        self.check_guards(&plan)?;
        let sealed = Sealed::new(self.guards(), plan);
        let sealed = match step {
            Some(step) => sealed.with_step(step),
            None => sealed,
        };
        Ok(self.db.commit(sealed).await?)
    }
    /// Commits the plan of a publisher that makes `generation` visible. Returns the generation of an
    /// earlier delivery of the same request.
    pub(crate) async fn commit_publication(
        &self,
        collection: &Collection,
        plan: Plan,
        intent: Intent,
        generation: i64,
    ) -> Result<Option<i64>, Error> {
        self.check_collection(collection, &self.space, true)?;
        self.check_guards(&plan)?;
        let earlier = self.commit_once(plan, intent, Some(generation)).await?;
        // A receipt without one belongs to an edit.
        let generation = |row: Row| row.int("generation").map_err(|_| Error::RequestReused);
        earlier.map(generation).transpose()
    }

    /// Commits `plan` together with the guards of this principal, the receipt and, for a person, the
    /// audit entry.
    pub async fn commit(&self, plan: Plan, intent: Intent) -> Result<Receipt, Error> {
        self.check_plan(&plan)?;
        let earlier = self.commit_once(plan, intent, None).await?;
        Ok(Receipt {
            replayed: earlier.is_some(),
        })
    }
    /// Returns the receipt when the request was committed before.
    async fn commit_once(
        &self,
        mut plan: Plan,
        intent: Intent,
        generation: Option<i64>,
    ) -> Result<Option<Row>, Error> {
        let Intent::Request { id, digest, action } = intent else {
            if let Principal::Person { .. } = self.who {
                return Err(Error::Forbidden("a commit without a request"));
            }
            self.db.commit(Sealed::new(self.guards(), plan)).await?;
            return Ok(None);
        };
        let key = Key::new(&RECEIPTS, &self.space, [self.actor(), id]);
        let row = Row::new()
            .set("digest", digest.as_str())
            .set("at", Value::InSeconds(0))
            .set("generation", generation);
        plan.ops.push(Op::Insert(key.clone(), row));
        let error = match self.commit_audited(plan, action).await {
            Ok(()) => return Ok(None),
            Err(Error::Forbidden("access")) => StoreError::Conflict("access"),
            Err(Error::Store(error @ (StoreError::Conflict(_) | StoreError::Unknown))) => error,
            Err(error) => return Err(error),
        };
        // The earlier delivery moved the versions, so its repetition may fail on any guard.
        let rows = match self.db.read(vec![Keyed::one(key).into()]).await {
            Ok(rows) => rows,
            Err(_) => return Err(error.into()),
        };
        match rows.into_iter().flatten().next() {
            None => Err(error.into()),
            Some(row) if row.text("digest")? == digest => Ok(Some(row)),
            Some(_) => Err(Error::RequestReused),
        }
    }
    /// Commits of one space take turns at the end of its audit chain. Who comes second writes its
    /// entry again behind the new end, with the same plan.
    async fn commit_audited(&self, plan: Plan, action: &str) -> Result<(), Error> {
        let Principal::Person { ledger, .. } = &self.who else {
            return Ok(self.db.commit(Sealed::new(self.guards(), plan)).await?);
        };
        loop {
            let entry = Entry {
                sequence: 0,
                at: ledger.now,
                actor: self.actor(),
                feature: self.feature.0.into(),
                action: action.into(),
            };
            let audit = ledger.append(self.db, &self.space, entry).await?;
            let sealed = Sealed::new(self.guards(), plan.clone()).with_audit(audit);
            match self.db.commit(sealed).await {
                Err(StoreError::Conflict("audit")) => {}
                other => return Ok(other?),
            }
        }
    }
    /// What people did in this space with the feature of this access, from the `limit` entries
    /// after number `after`.
    pub async fn audit(&self, after: i64, limit: u32) -> Result<History, Error> {
        match &self.who {
            Principal::Person { ledger, .. } => {
                let feature = self.feature.0;
                ledger
                    .read(self.db, &self.space, feature, after, limit)
                    .await
            }
            _ => Err(Error::Forbidden("audit")),
        }
    }

    /// Commits the last step of a job and releases the job in the same commit. With `again` it is
    /// due in that many seconds, without it the job is gone.
    pub async fn finish(self, mut plan: Plan, again: Option<u32>) -> Result<(), Error> {
        self.check_plan(&plan)?;
        let Some(Guard::Lease { key, fence, .. }) = self.job() else {
            return Err(Error::Forbidden("job"));
        };
        plan.ops.push(match again {
            Some(seconds) => Op::Update(
                key.clone(),
                *fence,
                Row::new()
                    .set("due_at", Value::InSeconds(seconds))
                    .set("lease_until", Value::InSeconds(0)),
            ),
            None => Op::Delete(key.clone(), *fence),
        });
        Ok(self.db.commit(Sealed::new(self.guards(), plan)).await?)
    }
}

/// The page must hold every declared chunk from `from` on, up to `limit`, and no other.
fn whole(mut page: Vec<Row>, from: i64, limit: u32) -> Result<Vec<Row>, Error> {
    let Some(first) = page.first() else {
        return Ok(page);
    };
    let want = from.max(0)..first.int("chunks")?.min(from.saturating_add(limit.into()));
    page.retain(|row| row.int("idx").is_ok());
    let indexes = page.iter().map(|row| row.int("idx").ok());
    if indexes.eq(want.map(Some)) {
        Ok(page)
    } else {
        Err(Error::Incomplete)
    }
}
