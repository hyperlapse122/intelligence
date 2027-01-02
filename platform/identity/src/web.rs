//! Web sessions. The cookie is opaque, and the database keeps only its digest.
use crate::{
    Error, Host, Id, Identity, Issuer, Person, Sealed, Secret, code_flow,
    people::{Credential, For, active, admission, person_key, sign_in_key},
    secret::{self, digest},
    service::{CALLS, SIGN_INS, again, settle},
    tables::{self, FLOW, SESSION},
    token::{Door, Proof},
};
use platform_store::{Key, Keyed, Plan, Row, Value};

/// A session ends after eight hours, or with the proof of the issuer if that is sooner.
const LONGEST: i64 = 8 * 3_600;
/// Seconds to come back from the issuer.
const FLOW_LASTS: u32 = 600;
const SESSION_COOKIE: &str = "__Host-session";
const FLOW_COOKIE: &str = "__Host-sign-in";

/// What a request on the web hostname carries.
#[derive(Clone, Copy, Default)]
pub struct WebRequest<'a> {
    /// The `Cookie` header.
    pub cookies: Option<&'a str>,
    /// The `Cf-Access-Jwt-Assertion` header. Only Access sends one. Whatever else a request calls a
    /// token has no meaning here.
    pub assertion: Option<&'a str>,
    /// The `Origin` header.
    pub origin: Option<&'a str>,
    /// Everything but `GET` and `HEAD`.
    pub writes: bool,
}
/// A new session. Answer with these `Set-Cookie` headers on a page of the own site, so that the
/// browser sends the strict cookie with the next step.
#[derive(Debug)]
pub struct WebSession {
    pub person: Id,
    pub set_cookies: Vec<Secret>,
}
/// Where the browser goes to sign in, and the `Set-Cookie` header that brings it back.
#[derive(Debug)]
pub struct Redirect {
    pub url: Secret,
    pub set_cookie: Secret,
}

fn set_cookie(name: &str, value: &str, same_site: &str, seconds: i64) -> Secret {
    Secret::new(format!(
        "{name}={value}; Path=/; Secure; HttpOnly; SameSite={same_site}; Max-Age={seconds}"
    ))
}
fn cookie<'a>(header: Option<&'a str>, name: &str) -> Result<&'a str, Error> {
    let mut pairs = header.unwrap_or_default().split(';');
    pairs
        .find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
        .ok_or(Error::SignIn("no cookie"))
}
fn flow_key(secret: &str) -> Key {
    Key::new(&FLOW, &tables::shared(), [digest("flow", secret)])
}

impl Identity {
    fn own_origin(&self, origin: Option<&str>) -> Result<(), Error> {
        if origin == Some(self.settings.origin.as_str()) {
            Ok(())
        } else {
            Err(Error::Forbidden("origin"))
        }
    }

    /// Personal deployment: a browser that Access let in gets a session. `address` is the network
    /// address of the visitor, `code` an approval or the recovery code. Without a lost device it
    /// needs none, but one that is given must be right and is used up.
    pub async fn open_session(
        &self,
        host: &Host<'_>,
        request: &WebRequest<'_>,
        address: &str,
        code: Option<&str>,
    ) -> Result<WebSession, Error> {
        self.own_origin(request.origin)?;
        self.count(host, "sign-in", address, SIGN_INS).await?;
        let proof = self.prove(host, Door::Web, request.assertion).await?;
        let code = code.map(secret::code_digest);
        self.new_session(host, &proof, code.as_deref()).await
    }

    /// Company deployment: sends the browser to the issuer.
    pub async fn begin_sign_in(
        &self,
        host: &Host<'_>,
        origin: Option<&str>,
        address: &str,
        code: Option<&str>,
    ) -> Result<Redirect, Error> {
        self.own_origin(origin)?;
        if matches!(self.settings.issuer, Issuer::Access { .. }) {
            return Err(Error::Forbidden("issuer"));
        }
        self.count(host, "sign-in", address, SIGN_INS).await?;
        let secret = secret::token(host.entropy)?;
        let url = code_flow::url(&self.settings.issuer, secret.expose())?;
        let row = Row::new()
            .set("approval", code.map(secret::code_digest))
            .set("until", Value::InSeconds(FLOW_LASTS));
        let plan = Plan::new().insert(flow_key(secret.expose()), row);
        host.db.commit(Sealed::new(Vec::new(), plan)).await?;
        Ok(Redirect {
            url,
            // The way back comes from another site, so this one cannot be strict.
            set_cookie: set_cookie(FLOW_COOKIE, secret.expose(), "Lax", FLOW_LASTS.into()),
        })
    }
    /// Company deployment: the browser is back with `state` and `code` of the issuer.
    pub async fn finish_sign_in(
        &self,
        host: &Host<'_>,
        cookies: Option<&str>,
        state: &str,
        code: &str,
    ) -> Result<WebSession, Error> {
        let secret = cookie(cookies, FLOW_COOKIE)?;
        if state != code_flow::state(secret) {
            return Err(Error::SignIn("state"));
        }
        let key = flow_key(secret);
        let select = Keyed::one(key.clone()).current("until");
        let rows = host.db.read(vec![select.into()]).await?;
        let used = Error::SignIn("sign-in is over");
        let flow = rows.iter().flatten().next().ok_or(used.clone())?;
        // Used up before the code goes out, so one of two parallel answers goes on.
        let plan = Plan::new().delete(key, flow.version()?);
        if again(host.db.commit(Sealed::new(Vec::new(), plan)).await)? {
            return Err(used);
        }
        let token = code_flow::redeem(host, &self.settings.issuer, secret, code).await?;
        let nonce = code_flow::nonce(secret);
        let proof = self
            .prove(host, Door::Callback(&nonce), Some(token.expose()))
            .await?;
        let approval = flow.text("approval").ok();
        let mut session = self.new_session(host, &proof, approval).await?;
        session
            .set_cookies
            .push(set_cookie(FLOW_COOKIE, "", "Lax", 0));
        Ok(session)
    }

    pub(crate) async fn prove(
        &self,
        host: &Host<'_>,
        door: Door<'_>,
        token: Option<&str>,
    ) -> Result<Proof, Error> {
        self.settings
            .issuer
            .verify(host, &self.keys, door, token)
            .await
    }

    async fn new_session(
        &self,
        host: &Host<'_>,
        proof: &Proof,
        code: Option<&str>,
    ) -> Result<WebSession, Error> {
        let id = self.admitted(host, proof).await?;
        let lasts = (proof.until - host.now).min(LONGEST);
        let seconds = u32::try_from(lasts).map_err(|_| Error::SignIn("time"))?;
        let mut counted = false;
        loop {
            let sign_in = Keyed::one(sign_in_key(&id));
            let selects = vec![
                Keyed::one(person_key(&id)).into(),
                sign_in.clone().into(),
                sign_in.current("approval_until").into(),
            ];
            let rows = host.db.read(selects).await?;
            let admission = admission(&id, &rows[1], &rows[2], code, For::Session)?;
            let secret = secret::token(host.entropy)?;
            let key = Key::new(&SESSION, &id.space(), [digest("session", secret.expose())]);
            let row = Row::new()
                .set("epoch", admission.epoch)
                .set("until", Value::InSeconds(seconds));
            let mut plan = Plan::new()
                .guard(active(&id, &rows[0])?)
                .insert(key.clone(), row);
            if !counted {
                self.count_admitted(host, &id, admission.used).await?;
                counted = true;
            }
            plan.guards.extend(admission.guards);
            if admission.used {
                plan.ops.push(admission.update);
            }
            if again(settle(host, Vec::new(), plan, key, |_| true).await)? {
                continue;
            }
            let value = format!("{}.{}", id.as_str(), secret.expose());
            return Ok(WebSession {
                set_cookies: vec![set_cookie(SESSION_COOKIE, &value, "Strict", lasts)],
                person: id,
            });
        }
    }

    /// The person of a request on the web hostname. In the personal deployment Access sends its
    /// assertion with every request, and it must name the same person.
    pub async fn session(
        &self,
        host: &Host<'_>,
        request: &WebRequest<'_>,
    ) -> Result<Person, Error> {
        if request.writes {
            self.own_origin(request.origin)?;
        }
        let over = || Error::SignIn("session");
        let (id, secret) = cookie(request.cookies, SESSION_COOKIE)?
            .split_once('.')
            .ok_or_else(over)?;
        let id = Id::parse(id).map_err(|_| over())?;
        let digest = digest("session", secret);
        let key = Key::new(&SESSION, &id.space(), [digest.as_str()]);
        let mut selects = vec![
            Keyed::one(person_key(&id)).into(),
            Keyed::one(key).current("until").into(),
            Keyed::one(sign_in_key(&id)).into(),
        ];
        let access = matches!(self.settings.issuer, Issuer::Access { .. });
        if access {
            let proof = self.prove(host, Door::Web, request.assertion).await?;
            selects.push(Keyed::one(self.subject_key(&proof.subject)).into());
        }
        let rows = host.db.read(selects).await?;
        let session = rows[1].first().ok_or_else(over)?;
        let epoch = session.int("epoch")?;
        let current = rows[2].first().map(|r| r.int("epoch")).transpose()?;
        if current != Some(epoch) {
            return Err(over());
        }
        active(&id, &rows[0])?;
        if access {
            let subject = rows[3].first().map(|r| r.text("person")).transpose()?;
            if subject != Some(id.as_str()) {
                return Err(Error::Forbidden("person"));
            }
        }
        self.count(host, "session", &digest, CALLS).await?;
        let person = &rows[0][0];
        Ok(Person {
            id,
            administrator: person.int("administrator")? == 1,
            version: person.version()?,
            credential: Credential::Session {
                digest,
                version: session.version()?,
                epoch,
            },
        })
    }

    /// Ends this session at once. Answer with the returned `Set-Cookie` header.
    pub async fn sign_out(&self, host: &Host<'_>, who: &Person) -> Result<Secret, Error> {
        let (digest, ..) = who.in_session()?;
        let key = Key::new(&SESSION, &who.id.space(), [digest]);
        // A conflict does not tell that the session is over: a loss report changes its row too.
        loop {
            let rows = host.db.read(vec![Keyed::one(key.clone()).into()]).await?;
            let Some(row) = rows.iter().flatten().next() else {
                break;
            };
            let plan = Plan::new().delete(key.clone(), row.version()?);
            if !again(host.db.commit(Sealed::new(Vec::new(), plan)).await)? {
                break;
            }
        }
        Ok(set_cookie(SESSION_COOKIE, "", "Strict", 0))
    }
}
