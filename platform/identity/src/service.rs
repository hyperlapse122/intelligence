use crate::{
    Error, Id, Store, audit,
    jobs::Task,
    store::Sealed,
    tables::{self, DATA_KEY, POLICY, WINDOW},
    token::{Issuer, Keys},
};
use platform_store::{Feature, Guard, Key, Keyed, Op, Plan, Row, Space, StoreError};
use platform_vault::{Entropy, Keyring, Vault};
use std::pin::Pin;

pub use openidconnect::{HttpRequest, HttpResponse};

/// The issuer did not answer.
#[derive(Debug)]
pub struct Unreachable;
impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the issuer did not answer")
    }
}
impl std::error::Error for Unreachable {}

/// Requests to the issuer. An implementation must use TLS, must not follow redirects and must not
/// log: a request can hold the client secret, and a response holds tokens.
///
/// Several requests of a process can wait for one answer, and the one that asked may end first. So
/// the answer must come without it: a Worker passes the request to `waitUntil`. It must also come in
/// bounded time, as an error if need be.
pub trait Http: Send + Sync {
    fn send(
        &self,
        request: HttpRequest,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, Unreachable>> + Send>>;
}

/// What a host brings to one request.
#[derive(Clone, Copy)]
pub struct Host<'a> {
    pub db: &'a dyn Store,
    pub http: &'a dyn Http,
    pub entropy: &'a dyn Entropy,
    /// Seconds since 1970. Only the times inside tokens are compared with it.
    pub now: i64,
}

/// One deployment of one app.
#[derive(Debug)]
pub struct Settings {
    pub issuer: Issuer,
    /// The web hostname, such as `https://app.example.com`.
    pub origin: String,
    /// The subject at the issuer that becomes the first administrator: `sub` at Access, `oid` at
    /// Entra ID. Nobody else gets in without an administrator.
    pub first_administrator: String,
    /// Everything that signed-in people may touch.
    pub app: &'static Task,
    /// What a new person and a new team may do.
    pub features: &'static [Feature],
    /// The feature that reads the personal space. Without it a person cannot register a device.
    pub personal_reading: Feature,
}

/// Sign-in for one deployment. A process keeps one, because it caches the keys of the issuer.
pub struct Identity {
    pub(crate) settings: Settings,
    pub(crate) keyring: Keyring,
    pub(crate) keys: Keys,
    /// Of [`tables::shared`].
    vault: Vault,
}
impl Identity {
    pub async fn start(
        db: &dyn Store,
        entropy: &dyn Entropy,
        keyring: Keyring,
        settings: Settings,
    ) -> Result<Self, Error> {
        let host = settings.origin.strip_prefix("https://").unwrap_or_default();
        if host.is_empty() || host.contains('/') {
            return Err(Error::Settings("the origin is https:// and a hostname"));
        }
        settings.issuer.check()?;
        if settings.first_administrator.is_empty() {
            return Err(Error::Settings("name the first administrator"));
        }
        let space = tables::shared();
        loop {
            let rows = db.read(vec![data_key(&space)]).await?;
            if let Some(row) = rows.iter().flatten().next() {
                let vault = keyring.open(space.as_str(), row.blob("wrapped")?)?;
                return Ok(Self {
                    settings,
                    keyring,
                    keys: Keys::default(),
                    vault,
                });
            }
            let (_, wrapped) = keyring.create(space.as_str(), entropy)?;
            let plan = Plan::new().insert(
                Key::new(&DATA_KEY, &space, ["data"]),
                Row::new().set("wrapped", wrapped),
            );
            again(db.commit(Sealed::new(Vec::new(), plan)).await)?;
        }
    }

    /// The rows that every new space starts with.
    pub(crate) fn new_space(&self, host: &Host<'_>, space: &Space) -> Result<Plan, Error> {
        let (vault, wrapped) = self.keyring.create(space.as_str(), host.entropy)?;
        let mut plan = Plan::new().insert(
            Key::new(&DATA_KEY, space, ["data"]),
            Row::new().set("wrapped", wrapped),
        );
        plan.ops.push(audit::first(&vault, space, host.entropy)?);
        for feature in self.settings.features {
            plan = plan.insert(
                Key::new(&POLICY, space, [feature.0]),
                Row::new().set("allowed", 1),
            );
        }
        Ok(plan)
    }
    pub(crate) fn open_vault(&self, space: &Space, key: &Row) -> Result<Vault, Error> {
        Ok(self.keyring.open(space.as_str(), key.blob("wrapped")?)?)
    }

    pub(crate) fn tag(&self, table: &str, column: &str, value: &str) -> String {
        self.vault.tag(table, column, value)
    }
    /// Counts one use in the window of `who`, or refuses when it is full.
    pub(crate) async fn count(
        &self,
        host: &Host<'_>,
        what: &str,
        who: &str,
        max: i64,
    ) -> Result<(), Error> {
        let key = Key::new(
            &WINDOW,
            &tables::shared(),
            [self.tag("rate_window", what, who)],
        );
        let mut plan = Plan::new();
        plan.ops.push(Op::Count {
            key,
            max,
            seconds: 60,
        });
        match host.db.commit(Sealed::new(Vec::new(), plan)).await {
            Err(StoreError::Conflict("room")) => Err(Error::Limited),
            other => Ok(other?),
        }
    }
    /// Counts a sign-in that the state of the person or a code lets in. Nobody can use up the window
    /// with refused tries, or the finder of a lost phone would keep the person out. Codes have
    /// their own window, because without a reported loss the finder needs none.
    ///
    /// Parallel guesses meet the window of their address and the 120 random bits of a code. Ten tries
    /// a minute from each of a million addresses would take about 10^23 years.
    pub(crate) async fn count_admitted(
        &self,
        host: &Host<'_>,
        id: &Id,
        by_code: bool,
    ) -> Result<(), Error> {
        let what = if by_code { "person-code" } else { "person" };
        self.count(host, what, id.as_str(), SIGN_INS).await
    }
}

/// Sign-ins and registrations a minute. An address counts every try. A person counts only those that
/// [`Identity::count_admitted`] sees.
pub(crate) const SIGN_INS: i64 = 10;
/// Requests a minute of one session or device.
pub(crate) const CALLS: i64 = 120;

pub(crate) fn data_key(space: &Space) -> platform_store::Select {
    Keyed::one(Key::new(&DATA_KEY, space, ["data"])).into()
}

/// True when another commit came first: the caller reads again and decides again. Each round has a
/// winner, so this ends. A right that ended is no such case.
pub(crate) fn again(commit: Result<(), StoreError>) -> Result<bool, Error> {
    match commit {
        Ok(()) => Ok(false),
        Err(StoreError::Conflict(guard)) if guard != "access" => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// Commits a plan that makes or uses up a secret, which nobody has if the reply is lost. Then the
/// row at `key` tells whether the plan arrived: `mine` knows it by what no other commit writes. If
/// it did not, the same plan goes out again, and its guards let one copy through.
pub(crate) async fn settle(
    host: &Host<'_>,
    access: Vec<Guard>,
    plan: Plan,
    key: Key,
    mine: impl Fn(&Row) -> bool,
) -> Result<(), StoreError> {
    let mut lost = false;
    for _ in 0..3 {
        let commit = Sealed::new(access.clone(), plan.clone());
        let Err(error) = host.db.commit(commit).await else {
            return Ok(());
        };
        lost |= error == StoreError::Unknown;
        if !lost {
            return Err(error);
        }
        // A read that fails too is no answer, so the next round asks again.
        let rows = host.db.read(vec![Keyed::one(key.clone()).into()]).await;
        if rows.is_ok_and(|rows| rows.iter().flatten().next().is_some_and(&mine)) {
            return Ok(());
        }
    }
    Err(StoreError::Unknown)
}
