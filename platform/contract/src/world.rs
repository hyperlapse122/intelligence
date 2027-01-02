use platform_identity::{Error, Io, Rows, Sealed, Store};
use platform_store::{Select, StoreError, Table};
use platform_vault::{Entropy, VaultError};
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub type Future<'a, T> = Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// What a host gives to a case.
pub struct World<'a> {
    pub store: &'a dyn Store,
    pub entropy: &'a dyn Entropy,
    /// Only for short waits, which database time has to confirm.
    pub pause: &'a (dyn Fn(u32) -> Future<'static, ()> + Send + Sync),
    pub now_ms: &'a (dyn Fn() -> i64 + Send + Sync),
    /// Different for each run, so runs share a database.
    pub run: String,
}

#[derive(Debug)]
pub enum Fail {
    /// The contract does not hold. Only this proves that a control works.
    Violation(String),
    /// The case could not run to its end.
    Broken(String),
}
impl From<Error> for Fail {
    fn from(error: Error) -> Self {
        Self::Broken(error.to_string())
    }
}
impl From<StoreError> for Fail {
    fn from(error: StoreError) -> Self {
        Self::Broken(error.to_string())
    }
}
impl From<VaultError> for Fail {
    fn from(error: VaultError) -> Self {
        Self::Broken(error.to_string())
    }
}
/// A short note for the log.
pub type Check = Result<String, Fail>;

#[derive(Clone)]
pub struct Case {
    pub name: &'static str,
    pub run: for<'a> fn(&'a World<'a>) -> Future<'a, Check>,
    pub controls: &'static [&'static str],
}
macro_rules! case {
    ($f:ident $(, without $($guard:literal),+)?) => {
        $crate::world::Case {
            name: stringify!($f),
            run: |w| Box::pin($f(w)),
            controls: &[$($($guard),+)?],
        }
    };
}
pub(crate) use case;

pub fn same<T: PartialEq + std::fmt::Debug>(what: &str, got: &T, want: &T) -> Result<(), Fail> {
    if got == want {
        return Ok(());
    }
    let short = |v: &T| format!("{v:?}").chars().take(200).collect::<String>();
    Err(Fail::Violation(format!(
        "{what}: got {}, want {}",
        short(got),
        short(want)
    )))
}
/// The operation must fail in exactly this way.
pub fn refused<T>(what: &str, got: Result<T, Error>, want: &Error) -> Result<(), Fail> {
    match got {
        Ok(_) => Err(Fail::Violation(format!(
            "{what} was accepted, want: {want}"
        ))),
        Err(error) if error == *want => Ok(()),
        Err(error) => Err(Fail::Broken(format!("{what}: want {want}, got {error}"))),
    }
}
pub fn conflict(guard: &'static str) -> Error {
    Error::Store(StoreError::Conflict(guard))
}

/// What happens to one commit on its way to the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    /// The database is not reached, and the sender knows it.
    Refuse,
    /// The commit is applied and its reply is lost.
    Lose,
    /// As `Lose`, and the next read fails too.
    Cut,
    /// The reply is lost, and the commit arrives only with [`Faulty::deliver`].
    Hold,
}
/// Gives each commit the next of `faults`. Commits after the last one go through.
pub struct Faulty<'a> {
    store: &'a dyn Store,
    faults: Mutex<VecDeque<Fault>>,
    held: Mutex<Vec<Sealed>>,
    offline: AtomicBool,
}
impl<'a> Faulty<'a> {
    pub fn new(store: &'a dyn Store) -> Self {
        Self {
            store,
            faults: Mutex::default(),
            held: Mutex::default(),
            offline: false.into(),
        }
    }
    pub fn plan(&self, faults: impl IntoIterator<Item = Fault>) {
        *self.faults.lock().unwrap() = faults.into_iter().collect();
    }
    /// True when every planned fault has happened.
    pub fn over(&self) -> bool {
        self.faults.lock().unwrap().is_empty()
    }
    /// The oldest held commit reaches the database at last.
    pub async fn deliver(&self) -> Result<(), StoreError> {
        let commit = self.held.lock().unwrap().remove(0);
        self.store.commit(commit).await
    }
}
impl Store for Faulty<'_> {
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows> {
        if self.offline.swap(false, Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::Unavailable("offline".into())) });
        }
        self.store.read(selects)
    }
    fn commit(&self, commit: Sealed) -> Io<'_, ()> {
        let fault = self.faults.lock().unwrap().pop_front();
        Box::pin(async move {
            match fault.unwrap_or(Fault::None) {
                Fault::None => return self.store.commit(commit).await,
                Fault::Refuse => return Err(StoreError::Unavailable("offline".into())),
                Fault::Lose => self.store.commit(commit).await?,
                Fault::Cut => {
                    self.store.commit(commit).await?;
                    self.offline.store(true, Ordering::Relaxed);
                }
                Fault::Hold => self.held.lock().unwrap().push(commit),
            }
            Err(StoreError::Unknown)
        })
    }
}

/// Makes parallel work collide. After [`Meeting::of`] the next readers of a table wait until all of
/// them have read it, so each decides on the same state.
pub struct Meeting<'a> {
    store: &'a dyn Store,
    pause: &'a (dyn Fn(u32) -> Future<'static, ()> + Send + Sync),
    table: Mutex<&'static str>,
    missing: AtomicUsize,
}
impl<'a> Meeting<'a> {
    pub fn new(world: &World<'a>) -> Self {
        Self {
            store: world.store,
            pause: world.pause,
            table: Mutex::new(""),
            missing: AtomicUsize::new(0),
        }
    }
    pub fn of(&self, readers: usize, table: &Table) {
        *self.table.lock().unwrap() = table.name;
        self.missing.store(readers, Ordering::SeqCst);
    }
    fn joins(&self, selects: &[Select]) -> bool {
        let table = *self.table.lock().unwrap();
        let meets = |s: &Select| matches!(s, Select::Keyed(k) if k.key.table.name == table);
        let one_less = |n: usize| n.checked_sub(1);
        selects.iter().any(meets)
            && (self.missing)
                .try_update(Ordering::SeqCst, Ordering::SeqCst, one_less)
                .is_ok()
    }
}
impl Store for Meeting<'_> {
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows> {
        Box::pin(async move {
            let read = self.store.read(selects.clone()).await;
            if self.joins(&selects) {
                for _ in 0..5_000 {
                    if self.missing.load(Ordering::SeqCst) == 0 {
                        return read;
                    }
                    (self.pause)(1).await;
                }
                return Err(StoreError::Unavailable("a reader did not come".into()));
            }
            read
        })
    }
    fn commit(&self, commit: Sealed) -> Io<'_, ()> {
        self.store.commit(commit)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Meter {
    pub commits: Vec<i64>,
    pub reads: Vec<i64>,
}
/// Times every call of a store.
pub struct Metered<'a> {
    store: &'a dyn Store,
    now_ms: &'a (dyn Fn() -> i64 + Send + Sync),
    meter: Mutex<Meter>,
}
impl<'a> Metered<'a> {
    pub fn new(world: &World<'a>) -> Self {
        Self {
            store: world.store,
            now_ms: world.now_ms,
            meter: Mutex::default(),
        }
    }
    /// The calls since the last report: count, sum, median, 99th percentile and maximum.
    pub fn report(&self, what: &str) -> String {
        let meter = std::mem::take(&mut *self.meter.lock().unwrap());
        let line = |mut all: Vec<i64>| {
            all.sort_unstable();
            let at = |part: usize| all.get(all.len() * part / 100).or(all.last()).copied();
            format!(
                "n={} sum={} p50={} p99={} max={} ms",
                all.len(),
                all.iter().sum::<i64>(),
                at(50).unwrap_or(0),
                at(99).unwrap_or(0),
                all.last().copied().unwrap_or(0)
            )
        };
        format!(
            "{what}: commits {}; reads {}",
            line(meter.commits),
            line(meter.reads)
        )
    }
}
impl Store for Metered<'_> {
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows> {
        Box::pin(async move {
            let start = (self.now_ms)();
            let result = self.store.read(selects).await;
            self.meter
                .lock()
                .unwrap()
                .reads
                .push((self.now_ms)() - start);
            result
        })
    }
    fn commit(&self, commit: Sealed) -> Io<'_, ()> {
        Box::pin(async move {
            let start = (self.now_ms)();
            let result = self.store.commit(commit).await;
            self.meter
                .lock()
                .unwrap()
                .commits
                .push((self.now_ms)() - start);
            result
        })
    }
}
