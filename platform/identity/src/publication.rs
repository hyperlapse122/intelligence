use crate::{Access, Error, Intent};
use platform_store::{
    Guard, Keyed, Plan, Row, StoreError, Value, limits,
    staged::{Chunk, Collection, Entry, Item, Lease, Query, SetMove, Step, What, first_head},
};
use platform_vault::Entropy;
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};

/// Bytes of the rows or keys of one step as the statement holds them. Four sealed chunks of 256 KiB
/// fit. A step names its keys up to three times and still fits a batch.
const STEP_BYTES: usize = 1_500_000;
const STEP_ROWS: usize = 1_000;
/// Chunks that one step deletes, so a step never frees more than about 16 MiB.
const STEP_CHUNKS: i64 = 64;

#[derive(Clone, Debug)]
pub enum Body {
    Whole(Vec<u8>),
    /// In order, each at most 256 KiB.
    Chunks(Vec<Vec<u8>>),
}
#[derive(Clone, Debug)]
pub enum Change {
    Put {
        key: String,
        /// Of the content, to compare items without opening them.
        digest: String,
        readers: Option<String>,
        size: i64,
        body: Body,
    },
    Remove(String),
}

/// Where a publisher stands. A job stores it between two pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    /// The random name of the claim, which no other claim has.
    pub holder: String,
    pub fence: i64,
    pub generation: i64,
    /// Version of the stage row: a repeated or late step fails on it.
    pub step: i64,
    /// Chain over the keys, digests and lengths of all steps.
    pub digest: String,
}

/// What a request made visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Published {
    pub generation: i64,
    /// An earlier delivery of this request published it.
    pub replayed: bool,
}

/// Every row that was pushed and that the database has not confirmed, in order.
#[derive(Default)]
struct Owed {
    rows: VecDeque<(Entry, usize)>,
    bytes: usize,
    /// Rows of a step that was sent without an answer. It may have arrived, so it is sent again
    /// as it was. Another step in its place could never be confirmed.
    sent: usize,
}
impl Owed {
    fn add(&mut self, row: Entry, bytes: usize) {
        self.bytes += bytes;
        self.rows.push_back((row, bytes));
    }
    /// More than one step holds.
    fn overflows(&self) -> bool {
        self.rows.len() > STEP_ROWS || self.bytes > STEP_BYTES
    }
    /// The next step. It ends before a change of a key that it already writes, so the later step
    /// replaces the first one, and always has a row.
    fn step(&mut self) -> Vec<Entry> {
        if self.sent == 0 {
            let (mut keys, mut bytes) = (HashSet::new(), 0);
            let fits = self.rows.iter().take(STEP_ROWS).take_while(|(row, size)| {
                bytes += size;
                row.joins(&mut keys) && bytes <= STEP_BYTES
            });
            self.sent = fits.count().max(1).min(self.rows.len());
        }
        let rows = self.rows.iter().take(self.sent);
        rows.map(|(row, _)| row.clone()).collect()
    }
    /// The step arrived.
    fn paid(&mut self) {
        let paid = self.rows.drain(..self.sent).map(|(_, size)| size);
        self.bytes -= paid.sum::<usize>();
        self.sent = 0;
    }
}

/// The holder of the lease on one source, and the only writer of its tables. Nothing it writes is
/// visible before [`Self::publish`], and a publisher whose lease ended cannot write any more.
pub struct Publisher<'a> {
    access: &'a Access<'a>,
    collection: &'static Collection,
    source: String,
    lease: Lease,
    guards: Vec<Guard>,
    generation: i64,
    stage: Option<Position>,
    owed: Owed,
}
impl<'a> Publisher<'a> {
    /// Takes a free or expired lease, and creates the source if it is new. `guards` are checked
    /// again in every step, such as the version of the connector grant.
    pub async fn claim(
        access: &'a Access<'a>,
        collection: &'static Collection,
        source: &str,
        seconds: u32,
        guards: Vec<Guard>,
        entropy: &dyn Entropy,
    ) -> Result<Self, Error> {
        // With a name from the caller, the next claim could pass for a commit of this one.
        let mut run = [0; 16];
        entropy.fill(&mut run).map_err(|_| Error::Random)?;
        let holder = hex(&run);
        let key = collection.head_key(access.space(), source);
        let head = access.one(Keyed::one(key.clone())).await?;
        let mut plan = Plan::new();
        plan.guards.clone_from(&guards);
        let (plan, fence, generation) = match &head {
            None => (plan.insert(key, first_head(&holder, seconds)), 1, 0),
            Some(head) => {
                let version = head.version()?;
                let row = Row::new()
                    .set("holder", holder.as_str())
                    .set("lease_until", Value::InSeconds(seconds));
                let plan = plan
                    .guard(Guard::Expired(key.clone(), "lease_until"))
                    .update(key, version, row);
                (plan, version + 1, head.int("generation")?)
            }
        };
        access.commit_staged(collection, plan, None).await?;
        Ok(Self {
            access,
            collection,
            source: source.into(),
            lease: Lease {
                holder,
                fence,
                seconds,
            },
            guards,
            generation,
            stage: None,
            owed: Owed::default(),
        })
    }
    /// Continues at a stored position. The first step fails if the lease was lost since.
    pub fn resume(
        access: &'a Access<'a>,
        collection: &'static Collection,
        source: &str,
        seconds: u32,
        guards: Vec<Guard>,
        position: Position,
    ) -> Self {
        Self {
            access,
            collection,
            source: source.into(),
            lease: Lease {
                holder: position.holder.clone(),
                fence: position.fence,
                seconds,
            },
            guards,
            generation: position.generation - 1,
            stage: Some(position),
            owed: Owed::default(),
        }
    }
    /// Everything up to here is stored. `None` before [`Self::flush`] has written every change, so
    /// nobody continues in the middle of an item.
    pub fn position(&self) -> Option<&Position> {
        self.stage.as_ref().filter(|_| self.owed.rows.is_empty())
    }

    fn plan(&self) -> Plan {
        let head = self.collection.head_key(self.access.space(), &self.source);
        let mut plan = Plan::new().guard(Guard::Lease {
            key: head,
            holder: self.lease.holder.clone(),
            fence: self.lease.fence,
        });
        plan.guards.extend(self.guards.iter().cloned());
        plan
    }
    /// Adds to [`Self::plan`] that the stage at `at` is open and belongs to this lease.
    fn plan_at(&self, at: &Position) -> Plan {
        let stage = self.collection.stage_key(self.access.space(), &self.source);
        self.plan()
            .guard(Guard::Value(stage.clone(), "generation", at.generation))
            .guard(Guard::Value(stage, "fence", self.lease.fence))
    }
    async fn commit(&self, plan: Plan, step: Option<Step>) -> Result<(), Error> {
        let step = step.map(|step| self.step(step));
        self.access.commit_staged(self.collection, plan, step).await
    }
    fn step(&self, step: Step) -> SetMove {
        SetMove {
            collection: self.collection,
            space: self.access.space().clone(),
            source: self.source.clone(),
            lease: self.lease.clone(),
            step,
        }
    }
    async fn query(&self, what: What) -> Result<Vec<Row>, Error> {
        let query = Query {
            collection: self.collection,
            space: self.access.space().clone(),
            source: self.source.clone(),
            reader: None,
            what,
        };
        self.access.unpublished(query).await
    }
    async fn stage_row(&self) -> Result<Option<Row>, Error> {
        let key = self.collection.stage_key(self.access.space(), &self.source);
        self.access.one(Keyed::one(key)).await
    }
    /// Commits a step. When it fails or its reply is lost, the stage row tells whether an earlier
    /// delivery did exactly this.
    async fn commit_stage(
        &self,
        plan: Plan,
        step: Option<Step>,
        next: &Position,
    ) -> Result<(), Error> {
        let error = match self.commit(plan, step).await {
            Ok(()) => return Ok(()),
            Err(error @ Error::Store(StoreError::Conflict(_) | StoreError::Unknown)) => error,
            Err(error) => return Err(error),
        };
        match self.stage_row().await {
            Ok(Some(row))
                if row.int("fence") == Ok(next.fence)
                    && row.int("generation") == Ok(next.generation)
                    && row.version() == Ok(next.step)
                    && row.text("digest") == Ok(&next.digest) =>
            {
                Ok(())
            }
            _ => Err(error),
        }
    }

    /// Removes a bounded part of what an earlier publisher left. Returns false when all is gone.
    pub async fn undo(&mut self) -> Result<bool, Error> {
        let Some(row) = self.stage_row().await? else {
            return Ok(false);
        };
        let generation = row.int("generation")?;
        let limit = limits::PAGE;
        let added = self.query(What::Staged { generation, limit }).await?;
        let mut plan = self.plan();
        let (step, more) = if !added.is_empty() {
            let keys = bounded(&added)?;
            (Step::Drop { generation, keys }, true)
        } else {
            let marked = self.query(What::Marked { generation, limit }).await?;
            let keys = names(&marked)?;
            if keys.is_empty() {
                let stage = self.collection.stage_key(self.access.space(), &self.source);
                plan = plan.delete(stage, row.version()?);
                (Step::Clean { generation }, false)
            } else {
                (Step::Restore { generation, keys }, true)
            }
        };
        self.commit(plan, Some(step)).await?;
        Ok(more)
    }

    /// Opens the next generation. Fails while the stage of an earlier publisher is still there.
    pub async fn begin(&mut self) -> Result<(), Error> {
        let next = Position {
            holder: self.lease.holder.clone(),
            fence: self.lease.fence,
            generation: self.generation + 1,
            step: 1,
            // The fence makes the chain of every attempt its own.
            digest: format!("{}", self.lease.fence),
        };
        let row = Row::new()
            .set("generation", next.generation)
            .set("fence", next.fence)
            .set("digest", next.digest.as_str());
        let space = self.access.space();
        let head = self.collection.head_key(space, &self.source);
        // A stage for a generation that is already published would let steps change it.
        let plan = self
            .plan()
            .guard(Guard::Value(head, "generation", self.generation))
            .insert(self.collection.stage_key(space, &self.source), row);
        self.commit_stage(plan, None, &next).await?;
        self.stage = Some(next);
        Ok(())
    }

    /// Adds one change and writes steps while more than one is owed. The last change of a key wins.
    ///
    /// `Invalid` and `TooLarge` refuse the change for good. After any other error the publisher
    /// has the whole change and still owes it: go on with the next one or with [`Self::flush`].
    pub async fn push(&mut self, change: Change) -> Result<(), Error> {
        if self.stage.is_none() {
            return Err(NOT_OPEN);
        }
        let mut rows = Vec::new();
        match change {
            Change::Remove(key) => rows.push(Entry::Removed(key)),
            Change::Put {
                key,
                digest,
                readers,
                size,
                body,
            } => {
                let (sealed, chunks) = match body {
                    Body::Whole(sealed) => (Some(sealed), Vec::new()),
                    Body::Chunks(chunks) => (None, chunks),
                };
                rows.push(Entry::Item(Item {
                    key: key.clone(),
                    digest,
                    readers,
                    size,
                    chunks: i64::try_from(chunks.len()).unwrap_or(i64::MAX),
                    sealed,
                }));
                rows.extend((0..).zip(chunks).map(|(index, sealed)| {
                    Entry::Chunk(Chunk {
                        key: key.clone(),
                        index,
                        sealed,
                    })
                }));
            }
        }
        // All or nothing, and nothing that no step could ever write.
        let sizes: Result<Vec<_>, _> = rows
            .iter()
            .map(|row| row.size(self.access.space(), &self.source))
            .collect();
        for (row, size) in rows.into_iter().zip(sizes?) {
            self.owed.add(row, size);
        }
        while self.owed.overflows() {
            self.pay().await?;
        }
        Ok(())
    }
    /// Writes everything that is owed. After an error the rest is still owed.
    pub async fn flush(&mut self) -> Result<(), Error> {
        while !self.owed.rows.is_empty() {
            self.pay().await?;
        }
        Ok(())
    }
    /// Writes one step.
    async fn pay(&mut self) -> Result<(), Error> {
        let at = self.stage.clone().ok_or(NOT_OPEN)?;
        let rows = self.owed.step();
        let mut hash = Sha256::new();
        // Lengths keep two different lists from hashing alike. Of a body only the length counts:
        // sealing it again gives other bytes, and another length is another cut of the content.
        let length = |body: &[u8]| (body.len() as u64).to_be_bytes();
        let mut part = |bytes: &[u8]| {
            hash.update(length(bytes));
            hash.update(bytes);
        };
        part(at.digest.as_bytes());
        for row in &rows {
            match row {
                Entry::Item(item) => {
                    part(b"item");
                    part(item.key.as_bytes());
                    part(item.digest.as_bytes());
                    part(&[u8::from(item.readers.is_some())]);
                    part(item.readers.as_deref().unwrap_or_default().as_bytes());
                    part(&item.size.to_be_bytes());
                    part(&item.chunks.to_be_bytes());
                    part(&length(item.sealed.as_deref().unwrap_or_default()));
                }
                Entry::Chunk(chunk) => {
                    part(b"chunk");
                    part(chunk.key.as_bytes());
                    part(&chunk.index.to_be_bytes());
                    part(&length(&chunk.sealed));
                }
                Entry::Removed(key) => {
                    part(b"removed");
                    part(key.as_bytes());
                }
            }
        }
        let next = Position {
            step: at.step + 1,
            digest: hex(&hash.finalize()),
            ..at.clone()
        };
        let stage = self.collection.stage_key(self.access.space(), &self.source);
        let plan = self.plan_at(&at).update(
            stage,
            at.step,
            Row::new().set("digest", next.digest.as_str()),
        );
        let generation = at.generation;
        let step = Step::Write { generation, rows };
        self.commit_stage(plan, Some(step), &next).await?;
        self.owed.paid();
        self.stage = Some(next);
        Ok(())
    }

    /// Makes the generation visible and releases the lease, in one small commit. `sealed` is state
    /// of the app for the head row. Returns the generation. A repetition with the same state finds
    /// its own commit, and one with another state is a conflict.
    ///
    /// For jobs. A person needs [`Self::publish_request`].
    pub async fn publish(mut self, sealed: Option<Vec<u8>>) -> Result<i64, Error> {
        self.flush().await?;
        let at = self.stage.clone().ok_or(NOT_OPEN)?;
        let error = match self.publish_as(&at, sealed.clone(), Intent::Step).await {
            Ok(_) => return Ok(at.generation),
            Err(error @ Error::Store(StoreError::Conflict(_) | StoreError::Unknown)) => error,
            Err(error) => return Err(error),
        };
        let head = self.collection.head_key(self.access.space(), &self.source);
        match self.access.one(Keyed::one(head)).await {
            Ok(Some(head))
                if head.int("generation") == Ok(at.generation)
                    && head.text("digest") == Ok(&at.digest)
                    && head.get("sealed") == Some(&sealed.into()) =>
            {
                Ok(at.generation)
            }
            _ => Err(error),
        }
    }
    /// The same for a request, with its receipt and, for a person, the audit entry in the commit that
    /// makes the generation visible. The steps before it change nothing that anybody sees and have
    /// neither.
    ///
    /// A request publishes once, also when its rows were staged a second time. That stage stays
    /// until the lease ends and the next publisher undoes it.
    pub async fn publish_request(
        mut self,
        sealed: Option<Vec<u8>>,
        request: Intent,
    ) -> Result<Published, Error> {
        self.flush().await?;
        let at = self.stage.clone().ok_or(NOT_OPEN)?;
        let earlier = self.publish_as(&at, sealed, request).await?;
        Ok(Published {
            generation: earlier.unwrap_or(at.generation),
            replayed: earlier.is_some(),
        })
    }
    async fn publish_as(
        &self,
        at: &Position,
        sealed: Option<Vec<u8>>,
        intent: Intent,
    ) -> Result<Option<i64>, Error> {
        let space = self.access.space();
        let row = Row::new()
            .set("generation", at.generation)
            .set("digest", at.digest.as_str())
            .set("sealed", sealed)
            .set("lease_until", Value::InSeconds(0));
        let plan = self
            .plan_at(at)
            .update(
                self.collection.head_key(space, &self.source),
                self.lease.fence,
                row,
            )
            .delete(self.collection.stage_key(space, &self.source), at.step);
        self.access
            .commit_publication(self.collection, plan, intent, at.generation)
            .await
    }

    /// Readers below `floor` have to start again. Only then may [`Self::sweep`] delete rows. An
    /// open stage moves to the new fence, so take [`Self::position`] again. After
    /// [`StoreError::Unknown`] call it once more with the same floor.
    pub async fn raise_floor(&mut self, floor: i64) -> Result<(), Error> {
        let space = self.access.space();
        let key = self.collection.head_key(space, &self.source);
        let fence = self.lease.fence + 1;
        // No other claim has this holder, so a head like this means that this commit arrived.
        let mine = |head: &Row| {
            head.version() == Ok(fence)
                && head.text("holder") == Ok(&self.lease.holder)
                && head.int("floor") == Ok(floor)
        };
        let head = self.access.one(Keyed::one(key.clone())).await?;
        let head = head.ok_or(Error::Reset)?;
        if floor < head.int("floor")? || floor > head.int("generation")? {
            return Err(
                StoreError::Invalid("the floor lies between the old one and the head").into(),
            );
        }
        if !mine(&head) {
            let row = Row::new()
                .set("floor", floor)
                .set("lease_until", Value::InSeconds(self.lease.seconds));
            let mut plan = self.plan().update(key.clone(), self.lease.fence, row);
            if let Some(at) = &self.stage {
                let stage = self.collection.stage_key(space, &self.source);
                plan = plan.update(stage, at.step, Row::new().set("fence", fence));
            }
            match self.commit(plan, None).await {
                Ok(()) => {}
                Err(error @ Error::Store(StoreError::Unknown)) => {
                    match self.access.one(Keyed::one(key)).await {
                        Ok(Some(head)) if mine(&head) => {}
                        _ => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            }
        }
        self.lease.fence = fence;
        if let Some(at) = &mut self.stage {
            at.fence = fence;
            at.step += 1;
        }
        Ok(())
    }
    /// Deletes a bounded number of dead rows. Returns false when none is left.
    pub async fn sweep(&mut self) -> Result<bool, Error> {
        let limit = limits::PAGE;
        let keys = bounded(&self.query(What::Dead { limit }).await?)?;
        if keys.is_empty() {
            return Ok(false);
        }
        self.commit(self.plan(), Some(Step::Sweep { keys })).await?;
        Ok(true)
    }
}
const NOT_OPEN: Error = Error::Store(StoreError::Invalid("the publisher has no open generation"));

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
/// The first keys that one parameter holds, but at least one.
fn names(rows: &[Row]) -> Result<Vec<String>, StoreError> {
    let (mut keys, mut bytes) = (Vec::new(), 0);
    for row in rows {
        let key = row.text("item_key")?;
        bytes += limits::json_bytes(key) + 1;
        if !keys.is_empty() && bytes > STEP_BYTES {
            break;
        }
        keys.push(key.into());
    }
    Ok(keys)
}
/// As [`names`], with at most [`STEP_CHUNKS`] chunks together.
fn bounded(rows: &[Row]) -> Result<Vec<String>, StoreError> {
    let (mut count, mut chunks) = (0, 0);
    for row in rows {
        chunks += row.int("chunks")?;
        if count > 0 && chunks > STEP_CHUNKS {
            break;
        }
        count += 1;
    }
    names(&rows[..count])
}
