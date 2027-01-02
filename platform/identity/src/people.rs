//! People, teams and what they may do.
use crate::{
    Access, Error, Host, Id, Identity, Sealed,
    access::Principal,
    audit::Ledger,
    service::{again, data_key},
    tables::{self, DEVICE, MEMBER, PERSON, POLICY, SESSION, SIGN_IN, SUBJECT, TEAM},
    token::Proof,
};
use platform_store::{Feature, Guard, Key, Keyed, Op, Plan, Row, Select};

/// Someone who signed in, with the session or device that proves it. Only this crate makes one.
#[derive(Clone)]
pub struct Person {
    pub(crate) id: Id,
    pub(crate) administrator: bool,
    pub(crate) version: i64,
    pub(crate) credential: Credential,
}
#[derive(Clone)]
pub(crate) enum Credential {
    Session {
        digest: String,
        version: i64,
        epoch: i64,
    },
    Device {
        id: Id,
        version: i64,
    },
}
impl std::fmt::Debug for Person {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Person({})", self.id.as_str())
    }
}
impl Person {
    pub fn id(&self) -> &Id {
        &self.id
    }
    /// The device, or `None` in a web session.
    pub fn device(&self) -> Option<&Id> {
        match &self.credential {
            Credential::Device { id, .. } => Some(id),
            Credential::Session { .. } => None,
        }
    }
    fn session_key(&self, digest: &str) -> Key {
        Key::new(&SESSION, &self.id.space(), [digest])
    }
    /// What must still hold in every commit of this person.
    pub(crate) fn guards(&self) -> Vec<Guard> {
        let mut guards = vec![Guard::Version(person_key(&self.id), self.version)];
        match &self.credential {
            Credential::Session { digest, epoch, .. } => {
                guards.extend([
                    // Fails without the row too.
                    Guard::Before(self.session_key(digest), "until"),
                    Guard::Value(sign_in_key(&self.id), "epoch", *epoch),
                ]);
            }
            Credential::Device { id, version } => {
                guards.push(Guard::Version(device_key(&self.id, id), *version));
            }
        }
        guards
    }
    /// The same for a read: [`Self::holds`] checks the rows of these selects.
    fn selects(&self) -> Vec<Select> {
        let credential = match &self.credential {
            Credential::Session { digest, .. } => {
                Keyed::one(self.session_key(digest)).current("until")
            }
            Credential::Device { id, .. } => Keyed::one(device_key(&self.id, id)),
        };
        [
            Keyed::one(person_key(&self.id)),
            credential,
            Keyed::one(sign_in_key(&self.id)),
        ]
        .map(Select::from)
        .into()
    }
    fn holds(&self, person: &[Row], credential: &[Row], sign_in: &[Row]) -> Result<(), Error> {
        let version = |rows: &[Row]| rows.first().map(Row::version).transpose();
        let same = match &self.credential {
            Credential::Session { epoch, .. } => {
                let now = sign_in.first().map(|r| r.int("epoch")).transpose()?;
                !credential.is_empty() && now == Some(*epoch)
            }
            Credential::Device { version: v, .. } => version(credential)? == Some(*v),
        };
        if same && version(person)? == Some(self.version) {
            Ok(())
        } else {
            Err(Error::Forbidden("access"))
        }
    }
    /// How a person signs in is changed only in a web session, never by a device, which can be lost.
    pub(crate) fn in_session(&self) -> Result<(&str, i64, i64), Error> {
        match &self.credential {
            Credential::Session {
                digest,
                version,
                epoch,
            } => Ok((digest, *version, *epoch)),
            Credential::Device { .. } => Err(Error::Forbidden("session")),
        }
    }
    /// An administrator of the deployment, in a web session.
    pub(crate) fn administers(&self) -> Result<(), Error> {
        self.in_session()?;
        if self.administrator {
            Ok(())
        } else {
            Err(Error::Forbidden("administrator"))
        }
    }
}

/// Whose space a request is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requested {
    Personal,
    Team(Id),
}

pub(crate) fn person_key(id: &Id) -> Key {
    Key::new(&PERSON, &id.space(), [id.as_str()])
}
pub(crate) fn sign_in_key(id: &Id) -> Key {
    Key::new(&SIGN_IN, &id.space(), [id.as_str()])
}
pub(crate) fn device_key(person: &Id, id: &Id) -> Key {
    Key::new(&DEVICE, &person.space(), [id.as_str()])
}
fn team_key(team: &Id) -> Key {
    Key::new(&TEAM, &team.space(), [team.as_str()])
}
fn member_key(person: &Id, team: &Id) -> Key {
    Key::new(&MEMBER, &person.space(), [team.as_str()])
}
/// The guard of a switch that must be on.
fn on(key: Key, rows: &[Row], column: &str, name: &'static str) -> Result<Guard, Error> {
    match rows.first() {
        Some(row) if row.int(column)? == 1 => Ok(Guard::Version(key, row.version()?)),
        _ => Err(Error::Forbidden(name)),
    }
}
/// Inserts the row or changes the one that is there.
fn put(plan: Plan, key: Key, now: &[Row], row: Row) -> Result<Plan, Error> {
    Ok(match now.first() {
        None => plan.insert(key, row),
        Some(now) => plan.update(key, now.version()?, row),
    })
}

impl Identity {
    /// Opens one space for one feature. It reads every right again, so a long answer calls it for
    /// each page.
    pub async fn open<'a>(
        &self,
        host: &Host<'a>,
        who: &Person,
        space: &Requested,
        need: Feature,
    ) -> Result<Access<'a>, Error> {
        let (area, team) = match space {
            Requested::Personal => (who.id.space(), None),
            Requested::Team(team) => (team.space(), Some(team)),
        };
        let policy = Key::new(&POLICY, &area, [need.0]);
        // Without a team this is a row that nobody has.
        let member = member_key(&who.id, team.unwrap_or(&who.id));
        let mut selects = who.selects();
        selects.extend([
            Keyed::one(policy.clone()).into(),
            Keyed::one(member.clone()).into(),
            data_key(&area),
        ]);
        let rows = host.db.read(selects).await?;
        let [person, credential, sign_in, allowed, membership, key] = rows.as_slice() else {
            return Err(Error::Forbidden("access"));
        };
        who.holds(person, credential, sign_in)?;
        let mut guards = who.guards();
        if team.is_some() {
            guards.push(on(member, membership, "member", "team")?);
        }
        guards.push(on(policy, allowed, "allowed", "feature")?);
        let key = key.first().ok_or(Error::Forbidden("space"))?;
        let ledger = Ledger {
            vault: self.open_vault(&area, key)?,
            entropy: host.entropy,
            now: host.now,
        };
        let who = Principal::Person {
            id: who.id.clone(),
            guards,
            app: self.settings.app,
            ledger,
        };
        Ok(Access::new(host.db, who, area, need))
    }

    /// The person of a proof. The configured subject becomes the first administrator at its first
    /// sign-in. Anyone else needs an administrator first.
    pub(crate) async fn admitted(&self, host: &Host<'_>, proof: &Proof) -> Result<Id, Error> {
        loop {
            let select = Keyed::one(self.subject_key(&proof.subject)).into();
            let rows = host.db.read(vec![select]).await?;
            if let Some(row) = rows.iter().flatten().next() {
                return Id::parse(row.text("person")?);
            }
            if proof.subject != self.settings.first_administrator {
                return Err(Error::Forbidden("not admitted"));
            }
            let (id, plan) = self.new_person(host, &proof.subject, true)?;
            if !again(host.db.commit(Sealed::new(Vec::new(), plan)).await)? {
                return Ok(id);
            }
        }
    }
    pub(crate) fn subject_key(&self, subject: &str) -> Key {
        let issuer = self.settings.issuer.url();
        let tag = self.tag("subject", &issuer, subject);
        Key::new(&SUBJECT, &tables::shared(), [tag])
    }
    fn new_person(
        &self,
        host: &Host<'_>,
        subject: &str,
        administrator: bool,
    ) -> Result<(Id, Plan), Error> {
        let id = Id::random(host.entropy)?;
        let plan = self
            .new_space(host, &id.space())?
            .insert(
                self.subject_key(subject),
                Row::new().set("person", id.as_str()),
            )
            .insert(
                person_key(&id),
                Row::new()
                    .set("active", 1)
                    .set("administrator", i64::from(administrator)),
            )
            .insert(
                sign_in_key(&id),
                Row::new().set("guarded", 0).set("epoch", 0),
            );
        Ok((id, plan))
    }

    /// Lets a subject of the issuer sign in. Fails as `absent` when it already may.
    pub async fn admit(&self, host: &Host<'_>, by: &Person, subject: &str) -> Result<Id, Error> {
        by.administers()?;
        if subject.is_empty() {
            return Err(Error::Forbidden("subject"));
        }
        let (id, plan) = self.new_person(host, subject, false)?;
        host.db.commit(Sealed::new(by.guards(), plan)).await?;
        Ok(id)
    }
    /// Disables a person everywhere at once, or enables them again.
    pub async fn set_active(
        &self,
        host: &Host<'_>,
        by: &Person,
        id: &Id,
        active: bool,
    ) -> Result<(), Error> {
        let change = Row::new().set("active", i64::from(active));
        self.change_person(host, by, id, change).await
    }
    pub async fn set_administrator(
        &self,
        host: &Host<'_>,
        by: &Person,
        id: &Id,
        administrator: bool,
    ) -> Result<(), Error> {
        let change = Row::new().set("administrator", i64::from(administrator));
        self.change_person(host, by, id, change).await
    }
    /// Nobody changes themselves, so an administrator always remains.
    async fn change_person(
        &self,
        host: &Host<'_>,
        by: &Person,
        id: &Id,
        change: Row,
    ) -> Result<(), Error> {
        by.administers()?;
        if *id == by.id {
            return Err(Error::Forbidden("own account"));
        }
        loop {
            let rows = host
                .db
                .read(vec![Keyed::one(person_key(id)).into()])
                .await?;
            let row = rows.iter().flatten().next();
            let version = row.ok_or(Error::Forbidden("person"))?.version()?;
            let plan = Plan::new().update(person_key(id), version, change.clone());
            if !again(host.db.commit(Sealed::new(by.guards(), plan)).await)? {
                return Ok(());
            }
        }
    }
    pub async fn create_team(&self, host: &Host<'_>, by: &Person) -> Result<Id, Error> {
        by.administers()?;
        let id = Id::random(host.entropy)?;
        let plan = self
            .new_space(host, &id.space())?
            .insert(team_key(&id), Row::new());
        host.db.commit(Sealed::new(by.guards(), plan)).await?;
        Ok(id)
    }
    pub async fn set_member(
        &self,
        host: &Host<'_>,
        by: &Person,
        team: &Id,
        id: &Id,
        member: bool,
    ) -> Result<(), Error> {
        by.administers()?;
        let keys = [team_key(team), person_key(id), member_key(id, team)];
        loop {
            let selects = keys.iter().map(|key| Keyed::one(key.clone()).into());
            let rows = host.db.read(selects.collect()).await?;
            if rows[0].is_empty() || rows[1].is_empty() {
                return Err(Error::Forbidden("team or person"));
            }
            let row = Row::new().set("member", i64::from(member));
            let plan = put(Plan::new(), keys[2].clone(), &rows[2], row)?;
            if !again(host.db.commit(Sealed::new(by.guards(), plan)).await)? {
                return Ok(());
            }
        }
    }
    /// Allows or withdraws a feature: in the own space by the person, in a team by an administrator.
    pub async fn allow(
        &self,
        host: &Host<'_>,
        by: &Person,
        space: &Requested,
        feature: Feature,
        allowed: bool,
    ) -> Result<(), Error> {
        by.in_session()?;
        // The row that owns the space. A person has a space with a data key too, so only the row of
        // the team tells that it is one.
        let (owner, area) = match space {
            Requested::Personal => (person_key(&by.id), by.id.space()),
            Requested::Team(team) => {
                by.administers()?;
                (team_key(team), team.space())
            }
        };
        let key = Key::new(&POLICY, &area, [feature.0]);
        loop {
            let keys = [owner.clone(), key.clone()];
            let selects = keys.map(|key| Keyed::one(key).into());
            let rows = host.db.read(selects.into()).await?;
            if rows[0].is_empty() {
                return Err(Error::Forbidden("team"));
            }
            let row = Row::new().set("allowed", i64::from(allowed));
            let plan = put(Plan::new(), key.clone(), &rows[1], row)?;
            if !again(host.db.commit(Sealed::new(by.guards(), plan)).await)? {
                return Ok(());
            }
        }
    }
    /// The guard that a person may still read their own space.
    pub(crate) fn reading_key(&self, id: &Id) -> Key {
        Key::new(&POLICY, &id.space(), [self.settings.personal_reading.0])
    }
    pub(crate) fn reading(&self, id: &Id, rows: &[Row]) -> Result<Guard, Error> {
        on(self.reading_key(id), rows, "allowed", "personal reading")
    }
}

/// The guard that a person is not disabled.
pub(crate) fn active(id: &Id, rows: &[Row]) -> Result<Guard, Error> {
    on(person_key(id), rows, "active", "person")
}

/// What a code opens, and the change of `sign_in` that uses it up.
pub(crate) struct Admission {
    pub epoch: i64,
    pub guards: Vec<Guard>,
    /// Goes into every registration too, so that parallel ones see each other.
    pub update: Op,
    /// The change is needed, because a code was used.
    pub used: bool,
}
/// What a code is used for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum For {
    Session,
    Device,
}
/// Lets the issuer alone in, unless a device was lost. Then it takes a code: a live approval or, for
/// a web session, the recovery code, which also ends every other session. A device cannot take it:
/// it could not approve a session afterwards, and the person would be locked out. A code that is
/// given always counts: somebody who uses one without a reported loss expects the same of it.
/// `live` has the row while its approval lasts.
pub(crate) fn admission(
    id: &Id,
    sign_in: &[Row],
    live: &[Row],
    code: Option<&str>,
    what: For,
) -> Result<Admission, Error> {
    let row = sign_in.first().ok_or(Error::Forbidden("person"))?;
    let (key, version, mut epoch) = (sign_in_key(id), row.version()?, row.int("epoch")?);
    let mut guards = vec![Guard::Version(key.clone(), version)];
    let mut change = Row::new();
    if let Some(code) = code {
        let is = |column| row.text(column).is_ok_and(|digest| digest == code);
        if is("approval") && !live.is_empty() {
            guards.push(Guard::Before(key.clone(), "approval_until"));
            change = change.set("approval", None::<String>);
        } else if what == For::Session && is("recovery") {
            epoch += 1;
            change = change
                .set("approval", None::<String>)
                .set("recovery", None::<String>)
                .set("epoch", epoch);
        } else {
            return Err(Error::Forbidden("approval"));
        }
    } else if row.int("guarded")? == 1 {
        return Err(Error::Forbidden("approval"));
    }
    Ok(Admission {
        epoch,
        guards,
        update: Op::Update(key, version, change),
        used: code.is_some(),
    })
}
