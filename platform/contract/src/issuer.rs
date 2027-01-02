//! Cloudflare Access and Microsoft Entra ID, as far as sign-in sees them. They answer inside the
//! process, and this crate is never part of a deployment.
use crate::world::{Fail, Future};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};
use platform_identity::{Http, HttpRequest, HttpResponse, Unreachable};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use url::{Url, form_urlencoded};

/// The time of the host in every case, in seconds. Only tokens are compared with it.
pub const NOW: i64 = 1_800_000_000;
pub const TEAM: &str = "team.cloudflareaccess.com";
pub const WEB: &str = "web-application";
pub const API: &str = "api-application";
pub const TENANT: &str = "11111111-2222-4333-8444-555555555555";
pub const SCOPE: &str = "app.use";
pub const CLIENT_SECRET: &str = "mock-client-secret";
pub const ORIGIN: &str = "https://app.example.com";
pub const REDIRECT: &str = "https://app.example.com/sign-in/done";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deployment {
    /// Cloudflare Access.
    Personal,
    /// Entra ID.
    Company,
}
impl Deployment {
    pub const BOTH: [Self; 2] = [Self::Personal, Self::Company];

    fn issuer(self) -> String {
        match self {
            Self::Personal => format!("https://{TEAM}"),
            Self::Company => format!("https://login.microsoftonline.com/{TENANT}/v2.0"),
        }
    }
    fn keys_url(self) -> String {
        match self {
            Self::Personal => format!("https://{TEAM}/cdn-cgi/access/certs"),
            Self::Company => {
                format!("https://login.microsoftonline.com/{TENANT}/discovery/v2.0/keys")
            }
        }
    }
}

/// Keys that only these tests know. The issuer publishes one of the first two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestKey {
    First,
    Second,
    Stranger,
}
impl TestKey {
    fn pem(self) -> &'static str {
        match self {
            Self::First => include_str!("../keys/first.pem"),
            Self::Second => include_str!("../keys/second.pem"),
            Self::Stranger => include_str!("../keys/stranger.pem"),
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Second => "second",
            Self::Stranger => "stranger",
        }
    }
    fn key(self) -> EncodingKey {
        EncodingKey::from_rsa_pem(self.pem().as_bytes()).expect("a test key")
    }
}
/// A signed token whose header names `kid`, whatever key signs it.
pub fn token(key: TestKey, kid: &str, claims: &Value) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(kid.into());
    encode(&header, claims, &key.key()).expect("a signed token")
}
/// `claims` with other values. `null` removes one.
pub fn with(mut claims: Value, changes: &Value) -> Value {
    for (name, value) in changes.as_object().into_iter().flatten() {
        if value.is_null() {
            claims.as_object_mut().map(|all| all.remove(name));
        } else {
            claims[name] = value.clone();
        }
    }
    claims
}

/// One sign-in page that somebody completed.
struct Login {
    subject: String,
    nonce: String,
    challenge: String,
}
struct State {
    key: TestKey,
    down: bool,
    keys_asked: usize,
    logins: HashMap<String, Login>,
    /// Codes handed out so far, so that none repeats.
    codes: usize,
    /// Changes to the claims of the next ID tokens.
    spoil: Value,
}
pub struct MockIssuer {
    pub deployment: Deployment,
    state: Mutex<State>,
}
impl MockIssuer {
    pub fn new(deployment: Deployment) -> Self {
        let state = State {
            key: TestKey::First,
            down: false,
            keys_asked: 0,
            logins: HashMap::new(),
            codes: 0,
            spoil: Value::Null,
        };
        Self {
            deployment,
            state: state.into(),
        }
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
    /// The second key replaces the first.
    pub fn rotate(&self) {
        self.state().key = TestKey::Second;
    }
    pub fn set_down(&self, down: bool) {
        self.state().down = down;
    }
    pub fn keys_asked(&self) -> usize {
        self.state().keys_asked
    }
    pub fn spoil_id_tokens(&self, changes: Value) {
        self.state().spoil = changes;
    }
    pub fn sign(&self, claims: &Value) -> String {
        let key = self.state().key;
        token(key, key.id(), claims)
    }

    /// What an app gets for a person.
    pub fn app_claims(&self, subject: &str) -> Value {
        match self.deployment {
            Deployment::Personal => self.access_claims(API, subject),
            Deployment::Company => with(
                self.entra_claims(API, subject),
                &json!({"scp": format!("openid {SCOPE}")}),
            ),
        }
    }
    /// The assertion that Access adds to a request on the web hostname.
    pub fn web_claims(&self, subject: &str) -> Value {
        self.access_claims(WEB, subject)
    }
    fn access_claims(&self, audience: &str, subject: &str) -> Value {
        json!({
            "iss": self.deployment.issuer(), "aud": [audience], "sub": subject, "type": "app",
            "email": "person@example.com", "iat": NOW, "nbf": NOW, "exp": NOW + 86_400,
        })
    }
    fn entra_claims(&self, audience: &str, subject: &str) -> Value {
        json!({
            "iss": self.deployment.issuer(), "aud": audience, "sub": "pairwise", "oid": subject,
            "tid": TENANT, "ver": "2.0", "iat": NOW, "nbf": NOW, "exp": NOW + 3_600,
        })
    }

    /// A person signs in on the page behind `url`. Returns the state and the code of the way back.
    pub fn authorize(&self, url: &str, subject: &str) -> Result<(String, String), Fail> {
        let url = Url::parse(url).map_err(|e| Fail::Broken(e.to_string()))?;
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        let get = |name: &str| query.get(name).cloned().unwrap_or_default();
        let page = format!("https://login.microsoftonline.com/{TENANT}/oauth2/v2.0/authorize");
        let scopes = get("scope");
        let right = url.as_str().split('?').next() == Some(&page)
            && get("client_id") == WEB
            && get("redirect_uri") == REDIRECT
            && get("response_type") == "code"
            && get("code_challenge_method") == "S256"
            && ["openid", "profile"].map(|s| scopes.split(' ').any(|t| t == s)) == [true; 2];
        if !right {
            return Err(Fail::Violation("the page refuses the request".into()));
        }
        let login = Login {
            subject: subject.into(),
            nonce: get("nonce"),
            challenge: get("code_challenge"),
        };
        let mut state = self.state();
        state.codes += 1;
        let code = format!("code-{}", state.codes);
        state.logins.insert(code.clone(), login);
        Ok((get("state"), code))
    }
    fn exchange(&self, body: &[u8]) -> Option<Value> {
        let form: HashMap<_, _> = form_urlencoded::parse(body).into_owned().collect();
        let get = |name: &str| form.get(name).map(String::as_str);
        let login = self.state().logins.remove(get("code")?)?;
        let challenge = BASE64.encode(Sha256::digest(get("code_verifier")?));
        let right = get("grant_type") == Some("authorization_code")
            && get("client_id") == Some(WEB)
            && get("client_secret") == Some(CLIENT_SECRET)
            && get("redirect_uri") == Some(REDIRECT)
            && challenge == login.challenge;
        if !right {
            return None;
        }
        let claims = with(
            self.entra_claims(WEB, &login.subject),
            &json!({"nonce": login.nonce}),
        );
        let claims = with(claims, &self.state().spoil);
        Some(json!({
            "token_type": "Bearer", "expires_in": 3_600, "access_token": "unused",
            "id_token": self.sign(&claims),
        }))
    }
    fn answer(&self, request: &HttpRequest) -> Result<(u16, Value), Unreachable> {
        if self.state().down {
            return Err(Unreachable);
        }
        let url = request.uri().to_string();
        if url == self.deployment.keys_url() {
            let mut state = self.state();
            state.keys_asked += 1;
            let mut jwk = Jwk::from_encoding_key(&state.key.key(), Algorithm::RS256)
                .expect("a public test key");
            jwk.common.key_id = Some(state.key.id().into());
            return Ok((200, json!({"keys": [jwk]})));
        }
        if url == format!("https://login.microsoftonline.com/{TENANT}/oauth2/v2.0/token") {
            let refused = json!({"error": "invalid_grant", "error_description": "quoted secret"});
            return Ok(match self.exchange(request.body()) {
                Some(tokens) => (200, tokens),
                None => (400, refused),
            });
        }
        Ok((404, Value::Null))
    }
}
impl Http for MockIssuer {
    fn send(&self, request: HttpRequest) -> Future<'static, Result<HttpResponse, Unreachable>> {
        let answer = self.answer(&request);
        Box::pin(async move {
            let (status, body) = answer?;
            let mut response = HttpResponse::new(body.to_string().into_bytes());
            *response.status_mut() = status.try_into().map_err(|_| Unreachable)?;
            let json = "application/json".try_into().map_err(|_| Unreachable)?;
            response.headers_mut().insert("content-type", json);
            Ok(response)
        })
    }
}
