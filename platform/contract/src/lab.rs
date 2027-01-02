//! One deployment with its issuer, and the browsers and apps of people.
use crate::fixture::{NOTES, SOURCES, TASK, opened, rights};
use crate::issuer::{
    API, CLIENT_SECRET, Deployment, MockIssuer, NOW, ORIGIN, REDIRECT, SCOPE, TEAM, TENANT, WEB,
};
use crate::world::{Fail, Meeting, World};
use platform_identity::{
    Access, ApiRequest, Error, Host, Id, Identity, Intent, Issuer, Person, Receipt, Requested,
    Secret, Settings, WebRequest, WebSession, jobs::Job,
};
use platform_store::{Feature, Key, Keyed, Plan, Row, Space, Table, Value};
use platform_vault::Keyring;
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Lab<'a> {
    pub w: &'a World<'a>,
    pub issuer: MockIssuer,
    pub identity: Identity,
    pub meeting: Meeting<'a>,
}
/// A browser after a sign-in.
#[derive(Clone)]
pub struct Browser {
    pub cookies: String,
    /// What Access adds to each request.
    pub assertion: Option<String>,
    pub person: Id,
}
/// An app after its registration.
#[derive(Clone)]
pub struct App {
    pub token: String,
    pub credential: String,
    pub id: Id,
}

/// The `Cookie` header of a browser that keeps these cookies.
pub fn kept(set_cookies: &[Secret]) -> String {
    let pairs = set_cookies.iter().filter_map(|c| {
        let (pair, rules) = c.expose().split_once(';')?;
        (!rules.contains("Max-Age=0")).then_some(pair)
    });
    pairs.collect::<Vec<_>>().join("; ")
}
pub fn settings(deployment: Deployment, first_administrator: String) -> Settings {
    let issuer = match deployment {
        Deployment::Personal => Issuer::Access {
            team: TEAM.into(),
            web: WEB.into(),
            api: API.into(),
        },
        Deployment::Company => Issuer::Entra {
            tenant: TENANT.into(),
            api: API.into(),
            scope: SCOPE.into(),
            web: WEB.into(),
            secret: Secret::new(CLIENT_SECRET),
            redirect: REDIRECT.into(),
        },
    };
    Settings {
        issuer,
        origin: ORIGIN.into(),
        first_administrator,
        app: &TASK,
        features: &[NOTES, SOURCES],
        personal_reading: NOTES,
    }
}

impl<'a> Lab<'a> {
    pub async fn new(w: &'a World<'a>, deployment: Deployment) -> Result<Self, Fail> {
        let keyring = Keyring::new("contract", [(1, [7; 32])])?;
        let settings = settings(deployment, format!("root-{}", w.run));
        Ok(Self {
            w,
            issuer: MockIssuer::new(deployment),
            identity: Identity::start(w.store, w.entropy, keyring, settings).await?,
            meeting: Meeting::new(w),
        })
    }
    pub fn host(&self) -> Host<'_> {
        self.host_at(NOW)
    }
    pub fn host_at(&self, now: i64) -> Host<'_> {
        Host {
            db: &self.meeting,
            http: &self.issuer,
            entropy: self.w.entropy,
            now,
        }
    }
    /// The subject of a person. Runs share a database, so it is new in each.
    pub fn subject(&self, name: &str) -> String {
        format!("{name}-{}", self.w.run)
    }
    /// A network address that nobody used before, also in another lab of the same run.
    pub fn address(&self) -> String {
        static USED: AtomicUsize = AtomicUsize::new(0);
        let n = USED.fetch_add(1, Ordering::Relaxed);
        format!("address-{n}-{}", self.w.run)
    }

    pub fn assertion(&self, name: &str) -> Option<String> {
        let claims = self.issuer.web_claims(&self.subject(name));
        (self.issuer.deployment == Deployment::Personal).then(|| self.issuer.sign(&claims))
    }
    pub fn app_token(&self, name: &str) -> String {
        self.issuer
            .sign(&self.issuer.app_claims(&self.subject(name)))
    }
    /// A whole sign-in in the browser. It needs a live session at the issuer and nothing else.
    pub async fn sign_in(&self, name: &str, code: Option<&str>) -> Result<Browser, Error> {
        let (host, address) = (self.host(), self.address());
        let assertion = self.assertion(name);
        let session = if assertion.is_some() {
            let request = WebRequest {
                assertion: assertion.as_deref(),
                origin: Some(ORIGIN),
                writes: true,
                cookies: None,
            };
            self.identity
                .open_session(&host, &request, &address, code)
                .await?
        } else {
            let (cookies, state, code) = self.at_issuer(name, code).await?;
            self.identity
                .finish_sign_in(&host, Some(&cookies), &state, &code)
                .await?
        };
        Ok(Self::browser(&session, assertion))
    }
    pub fn browser(session: &WebSession, assertion: Option<String>) -> Browser {
        Browser {
            cookies: kept(&session.set_cookies),
            assertion,
            person: session.person.clone(),
        }
    }
    /// Company: the cookies, state and code of a browser on its way back.
    pub async fn at_issuer(
        &self,
        name: &str,
        code: Option<&str>,
    ) -> Result<(String, String, String), Error> {
        let (host, address) = (self.host(), self.address());
        let to = self
            .identity
            .begin_sign_in(&host, Some(ORIGIN), &address, code)
            .await?;
        let back = self.issuer.authorize(to.url.expose(), &self.subject(name));
        let (state, code) = back.map_err(|_| Error::Issuer("the page"))?;
        Ok((kept(&[to.set_cookie]), state, code))
    }
    /// A request that reads.
    pub async fn visit(&self, browser: &Browser) -> Result<Person, Error> {
        let request = WebRequest {
            cookies: Some(&browser.cookies),
            assertion: browser.assertion.as_deref(),
            ..WebRequest::default()
        };
        self.identity.session(&self.host(), &request).await
    }
    /// A registration. It needs a live session at the issuer and nothing else.
    pub async fn register(&self, name: &str, code: Option<&str>) -> Result<App, Error> {
        let token = self.app_token(name);
        let made = self
            .identity
            .register_device(&self.host(), Some(&token), &self.address(), "phone", code)
            .await?;
        Ok(App {
            token,
            credential: made.credential.expose().into(),
            id: made.id,
        })
    }
    pub async fn call(&self, app: &App) -> Result<Person, Error> {
        let request = ApiRequest {
            token: Some(&app.token),
            device: Some(&app.credential),
        };
        self.identity.device(&self.host(), &request).await
    }

    /// The first administrator, in a new web session.
    pub async fn root(&self) -> Result<Person, Error> {
        self.visit(&self.sign_in("root", None).await?).await
    }
    /// Somebody whom the administrator lets in, in a new web session.
    pub async fn person(&self, root: &Person, name: &str) -> Result<(Browser, Person), Error> {
        self.identity
            .admit(&self.host(), root, &self.subject(name))
            .await?;
        let browser = self.sign_in(name, None).await?;
        let person = self.visit(&browser).await?;
        Ok((browser, person))
    }
    pub async fn open(&self, who: &Person, space: &Requested) -> Result<Access<'_>, Error> {
        self.identity.open(&self.host(), who, space, NOTES).await
    }
    pub async fn allow(
        &self,
        who: &Person,
        space: &Requested,
        feature: Feature,
        allowed: bool,
    ) -> Result<(), Error> {
        self.identity
            .allow(&self.host(), who, space, feature, allowed)
            .await
    }
    /// A minute passes for every limit.
    pub async fn minute(&self) -> Result<(), Fail> {
        let over = Row::new().set("until", Value::InSeconds(0));
        self.opened("identity")
            .await?
            .set(&opened::WINDOW, &over)
            .await
    }
    /// The space of `id`, with the database in hand.
    pub async fn opened(&self, space: &str) -> Result<Opened<'_>, Fail> {
        let space = Space::new(space);
        let job = rights(self.w.store, &space, &self.address(), &opened::ALL).await?;
        Ok(Opened { lab: self, job })
    }
}

/// Reads and changes the rows of identity past every rule.
pub struct Opened<'a> {
    lab: &'a Lab<'a>,
    job: Job,
}
impl Opened<'_> {
    fn access(&self) -> Access<'_> {
        self.job.open(self.lab.w.store, NOTES)
    }
    pub fn key(&self, table: &'static Table, id: &str) -> Key {
        Key::new(table, &self.job.space, [id])
    }
    pub async fn commit(&self, plan: Plan) -> Result<(), Fail> {
        self.access().commit(plan, Intent::Step).await?;
        Ok(())
    }
    /// Every row of the table in this space, in the order of the key.
    pub async fn rows(&self, table: &'static Table) -> Result<Vec<Row>, Fail> {
        const PAGE: u32 = 200;
        let all = || Key::new(table, &self.job.space, [] as [&str; 0]);
        let mut rows = self.access().read(vec![Keyed::first(all(), PAGE)]).await?;
        let mut out = rows.remove(0);
        while out.len() % PAGE as usize == 0
            && let Some(last) = out.last().and_then(|r| r.get(table.key[0].name)).cloned()
        {
            let next = Keyed::after(all(), last, PAGE);
            let page = self.access().read(vec![next]).await?.remove(0);
            if page.is_empty() {
                break;
            }
            out.extend(page);
        }
        Ok(out)
    }
    /// Sets columns of every row of the table.
    pub async fn set(&self, table: &'static Table, change: &Row) -> Result<(), Fail> {
        for rows in self.rows(table).await?.chunks(50) {
            let mut plan = Plan::new();
            for row in rows {
                let id = row.text(table.key[0].name)?;
                plan = plan.update(self.key(table, id), row.version()?, change.clone());
            }
            self.commit(plan).await?;
        }
        Ok(())
    }
}

/// An edit that the person asked for with this request id.
pub async fn edit(access: &Access<'_>, plan: Plan, id: &str) -> Result<Receipt, Error> {
    let intent = Intent::Request {
        id: id.into(),
        digest: id.into(),
        action: "edit",
    };
    access.commit(plan, intent).await
}
