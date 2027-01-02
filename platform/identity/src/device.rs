//! Devices, and what happens when one is lost.
//!
//! A device proves its person with the token of the issuer and itself with a secret of ours. After
//! a loss the sign-in that the issuer keeps on the lost device must open nothing new, also once the
//! person is back in. So from then on every new device and web session takes a code, until the person
//! switches that off in a session that they trust.
use crate::{
    Error, Host, Id, Identity, Issuer, Person, Sealed, Secret,
    people::{Credential, For, active, admission, device_key, person_key, sign_in_key},
    secret::{self, code_digest, digest},
    service::{CALLS, SIGN_INS, again, data_key, settle},
    tables::{DEVICE, SESSION},
    token::Door,
};
use platform_store::{Guard, Key, Keyed, Plan, Row, Value};

const MOST: usize = 20;
/// Seconds to use a new device for the first time.
const CONFIRM: u32 = 300;
/// Seconds to use an approval.
const APPROVAL: u32 = 900;

/// What a request on the API hostname carries.
#[derive(Clone, Copy, Default)]
pub struct ApiRequest<'a> {
    /// The token of the issuer: the `Cf-Access-Jwt-Assertion` header in the personal deployment, the
    /// bearer token in the company.
    pub token: Option<&'a str>,
    /// The credential of [`Registration`].
    pub device: Option<&'a str>,
}
#[derive(Debug)]
pub struct Registration {
    pub id: Id,
    /// Shown this once. The device sends it with every request.
    pub credential: Secret,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: Id,
    pub name: String,
    /// Milliseconds since 1970.
    pub created: i64,
    /// Set until the first use.
    pub confirm_by: Option<i64>,
}

fn devices(person: &Id) -> Key {
    Key::new(&DEVICE, &person.space(), [] as [&str; 0])
}
const PAGE: u32 = platform_store::limits::PAGE;
/// Devices that exist, and expired registrations.
fn split(all: &[Row], unconfirmed: &[Row]) -> (Vec<Row>, Vec<Row>) {
    all.iter()
        .cloned()
        .partition(|row| !unused(row) || unconfirmed.iter().any(|u| u.get("id") == row.get("id")))
}
fn id_of(row: &Row) -> Result<Id, Error> {
    Id::parse(row.text("id")?)
}
/// A registration that was never used. The finder of a lost phone could have prepared it.
fn unused(row: &Row) -> bool {
    row.int("confirm_by").is_ok()
}

impl Identity {
    /// Registers a device of a person who signed in at the issuer. `code` is an approval, which a
    /// registration needs after a device was lost. One that is given must be right and is used up.
    pub async fn register_device(
        &self,
        host: &Host<'_>,
        token: Option<&str>,
        address: &str,
        name: &str,
        code: Option<&str>,
    ) -> Result<Registration, Error> {
        if name.is_empty() || name.len() > 200 {
            return Err(Error::Forbidden("device name"));
        }
        self.count(host, "sign-in", address, SIGN_INS).await?;
        let proof = self.prove(host, Door::Api, token).await?;
        let person = self.admitted(host, &proof).await?;
        let code = code.map(code_digest);
        let space = person.space();
        let mut counted = false;
        loop {
            let sign_in = Keyed::one(sign_in_key(&person));
            let all = Keyed::first(devices(&person), PAGE);
            let selects = vec![
                Keyed::one(person_key(&person)).into(),
                sign_in.clone().into(),
                sign_in.current("approval_until").into(),
                all.clone().into(),
                all.current("confirm_by").into(),
                Keyed::one(self.reading_key(&person)).into(),
                data_key(&space),
            ];
            let rows = host.db.read(selects).await?;
            let mut plan = Plan::new()
                .guard(active(&person, &rows[0])?)
                .guard(self.reading(&person, &rows[5])?);
            let admission = admission(&person, &rows[1], &rows[2], code.as_deref(), For::Device)?;
            plan.guards.extend(admission.guards);
            plan.ops.push(admission.update);
            let (live, expired) = split(&rows[3], &rows[4]);
            if live.len() >= MOST {
                return Err(Error::Forbidden("20 devices"));
            }
            if !counted {
                self.count_admitted(host, &person, admission.used).await?;
                counted = true;
            }
            for row in &expired {
                let key = device_key(&person, &id_of(row)?);
                plan = plan
                    .guard(Guard::Expired(key.clone(), "confirm_by"))
                    .delete(key, row.version()?);
            }
            let id = Id::random(host.entropy)?;
            let secret = secret::token(host.entropy)?;
            let key = rows[6].first().ok_or(Error::Forbidden("person"))?;
            let vault = self.open_vault(&space, key)?;
            // The name never changes, so it stays sealed for the first version of the row.
            let name = vault.seal(
                DEVICE.name,
                &[id.as_str()],
                1,
                name.as_bytes(),
                host.entropy,
            )?;
            let row = Row::new()
                .set("digest", digest("device", secret.expose()))
                .set("name", name)
                .set("created", Value::InSeconds(0))
                .set("confirm_by", Value::InSeconds(CONFIRM));
            let key = device_key(&person, &id);
            plan = plan.insert(key.clone(), row);
            if again(settle(host, Vec::new(), plan, key, |_| true).await)? {
                continue;
            }
            let credential = format!("{}.{}", id.as_str(), secret.expose());
            return Ok(Registration {
                id,
                credential: Secret::new(credential),
            });
        }
    }

    /// The person of a request on the API hostname. It needs the token and the device secret: the
    /// token proves the person, and the secret names a device of that person.
    pub async fn device(&self, host: &Host<'_>, request: &ApiRequest<'_>) -> Result<Person, Error> {
        let proof = self.prove(host, Door::Api, request.token).await?;
        let no = || Error::Forbidden("device");
        let (id, secret) = request
            .device
            .and_then(|d| d.split_once('.'))
            .ok_or_else(no)?;
        let id = Id::parse(id).map_err(|_| no())?;
        let person = self.admitted(host, &proof).await?;
        let key = device_key(&person, &id);
        loop {
            let selects = vec![
                Keyed::one(person_key(&person)).into(),
                Keyed::one(key.clone()).into(),
                Keyed::one(key.clone()).current("confirm_by").into(),
            ];
            let rows = host.db.read(selects).await?;
            let row = rows[1].first().ok_or_else(no)?;
            if row.text("digest")? != digest("device", secret) {
                return Err(no());
            }
            let active = active(&person, &rows[0])?;
            let version = row.version()?;
            if unused(row) {
                if rows[2].is_empty() {
                    return Err(no());
                }
                let plan = Plan::new()
                    .guard(active)
                    .guard(Guard::Before(key.clone(), "confirm_by"))
                    .update(
                        key.clone(),
                        version,
                        Row::new().set("confirm_by", None::<i64>),
                    );
                again(host.db.commit(Sealed::new(Vec::new(), plan)).await)?;
                continue;
            }
            self.count(host, "device", id.as_str(), CALLS).await?;
            let row = &rows[0][0];
            return Ok(Person {
                administrator: row.int("administrator")? == 1,
                version: row.version()?,
                credential: Credential::Device { id, version },
                id: person,
            });
        }
    }

    /// The devices of the person, without their secrets or digests.
    pub async fn devices(&self, host: &Host<'_>, who: &Person) -> Result<Vec<Device>, Error> {
        who.in_session()?;
        let all =
            Keyed::first(devices(&who.id), PAGE).only(&["id", "name", "created", "confirm_by"]);
        let selects = vec![
            all.clone().into(),
            all.current("confirm_by").into(),
            data_key(&who.id.space()),
        ];
        let rows = host.db.read(selects).await?;
        let key = rows[2].first().ok_or(Error::Forbidden("person"))?;
        let vault = self.open_vault(&who.id.space(), key)?;
        let device = |row: &Row| {
            let id = id_of(row)?;
            let name = vault.open(DEVICE.name, &[id.as_str()], 1, row.blob("name")?)?;
            Ok(Device {
                name: String::from_utf8_lossy(&name).into_owned(),
                created: row.int("created")?,
                confirm_by: row.int("confirm_by").ok(),
                id,
            })
        };
        split(&rows[0], &rows[1]).0.iter().map(device).collect()
    }

    /// Removes a device. It fails at its next request and its next commit.
    ///
    /// `lost` also ends every other web session and every registration that was not used yet, and
    /// from now on a new session or device takes a code. This works for a device that is already
    /// gone too.
    pub async fn remove_device(
        &self,
        host: &Host<'_>,
        who: &Person,
        id: &Id,
        lost: bool,
    ) -> Result<(), Error> {
        let (session, session_version, epoch) = who.in_session()?;
        loop {
            let selects = vec![
                Keyed::one(sign_in_key(&who.id)).into(),
                Keyed::first(devices(&who.id), PAGE).into(),
            ];
            let rows = host.db.read(selects).await?;
            let sign_in = rows[0].first().ok_or(Error::Forbidden("person"))?;
            let mut plan = Plan::new();
            let mut found = false;
            for row in &rows[1] {
                let this = id_of(row)?;
                let named = this == *id;
                found |= named;
                if named || lost && unused(row) {
                    plan = plan.delete(device_key(&who.id, &this), row.version()?);
                }
            }
            if lost {
                let (key, version) = (sign_in_key(&who.id), sign_in.version()?);
                let change = Row::new()
                    .set("guarded", 1)
                    .set("epoch", epoch + 1)
                    .set("approval", None::<String>);
                let own = Key::new(&SESSION, &who.id.space(), [session]);
                plan = plan.update(key, version, change).update(
                    own,
                    session_version,
                    Row::new().set("epoch", epoch + 1),
                );
            } else if !found {
                return Err(Error::Forbidden("device"));
            }
            if !again(host.db.commit(Sealed::new(who.guards(), plan)).await)? {
                return Ok(());
            }
        }
    }

    /// A code that lets one new device or one new web session of this person in, within 15 minutes.
    /// It replaces the code before it.
    pub async fn approve(&self, host: &Host<'_>, who: &Person) -> Result<Secret, Error> {
        who.in_session()?;
        let now = self.sign_in(host, &who.id).await?;
        self.new_approval(host, who, &who.id, &now, Plan::new(), Row::new())
            .await
    }
    /// The same for someone who has no session left. It also ends every session of that person and
    /// every registration that was not used yet, and from now on the issuer alone opens nothing new
    /// for them. Devices in use stay until the person removes them.
    pub async fn approve_for(
        &self,
        host: &Host<'_>,
        by: &Person,
        id: &Id,
    ) -> Result<Secret, Error> {
        by.administers()?;
        if *id == by.id {
            return Err(Error::Forbidden("own account"));
        }
        let selects = vec![
            Keyed::one(sign_in_key(id)).into(),
            Keyed::first(devices(id), PAGE).into(),
        ];
        let rows = host.db.read(selects).await?;
        let now = rows[0].first().ok_or(Error::Forbidden("person"))?;
        let mut plan = Plan::new();
        for row in rows[1].iter().filter(|row| unused(row)) {
            plan = plan.delete(device_key(id, &id_of(row)?), row.version()?);
        }
        let change = Row::new()
            .set("guarded", 1)
            .set("epoch", now.int("epoch")? + 1);
        self.new_approval(host, by, id, now, plan, change).await
    }
    async fn new_approval(
        &self,
        host: &Host<'_>,
        by: &Person,
        id: &Id,
        now: &Row,
        plan: Plan,
        change: Row,
    ) -> Result<Secret, Error> {
        let code = secret::code(host.entropy)?;
        let change = change
            .set("approval", code_digest(code.expose()))
            .set("approval_until", Value::InSeconds(APPROVAL));
        self.change_sign_in(host, by, id, now, plan, change).await?;
        Ok(code)
    }

    /// A new recovery code for the personal deployment, which has no other administrator. It opens
    /// one web session and ends every other one. Offer it at the first sign-in. To replace a code
    /// takes the code, so that a thief with an open session cannot do it.
    pub async fn recovery_code(
        &self,
        host: &Host<'_>,
        who: &Person,
        current: Option<&str>,
    ) -> Result<Secret, Error> {
        who.in_session()?;
        if matches!(self.settings.issuer, Issuer::Entra { .. }) {
            return Err(Error::Forbidden("issuer"));
        }
        let now = self.sign_in(host, &who.id).await?;
        if let Ok(digest) = now.text("recovery")
            && current.map(code_digest).as_deref() != Some(digest)
        {
            return Err(Error::Forbidden("recovery code"));
        }
        let code = secret::code(host.entropy)?;
        let change = Row::new().set("recovery", code_digest(code.expose()));
        self.change_sign_in(host, who, &who.id, &now, Plan::new(), change)
            .await?;
        Ok(code)
    }

    /// The issuer alone is enough again for new devices and sessions. The person should first end
    /// the session that the issuer keeps on the lost device.
    pub async fn stop_approvals(&self, host: &Host<'_>, who: &Person) -> Result<(), Error> {
        who.in_session()?;
        let now = self.sign_in(host, &who.id).await?;
        let change = Row::new().set("guarded", 0).set("approval", None::<String>);
        self.change_sign_in(host, who, &who.id, &now, Plan::new(), change)
            .await
    }

    async fn sign_in(&self, host: &Host<'_>, id: &Id) -> Result<Row, Error> {
        let rows = host
            .db
            .read(vec![Keyed::one(sign_in_key(id)).into()])
            .await?;
        let row = rows.into_iter().flatten().next();
        row.ok_or(Error::Forbidden("person"))
    }
    /// Commits `change` with `plan`. Fails when the row changed since `now`, so nobody gets a code
    /// that is already replaced.
    async fn change_sign_in(
        &self,
        host: &Host<'_>,
        by: &Person,
        id: &Id,
        now: &Row,
        plan: Plan,
        change: Row,
    ) -> Result<(), Error> {
        let key = sign_in_key(id);
        let plan = plan.update(key.clone(), now.version()?, change.clone());
        let mine = |row: &Row| {
            let mut columns = change.columns().iter();
            columns.all(|(name, v)| matches!(v, Value::InSeconds(_)) || row.get(name) == Some(v))
        };
        Ok(settle(host, by.guards(), plan, key, mine).await?)
    }
}
