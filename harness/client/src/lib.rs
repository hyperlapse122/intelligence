//! The only door from an app server to the harness. Every request gets its own signed token.
//!
//! The signing key stays on the app server. A device or a browser never holds it.
pub use ::http::StatusCode;
use ::http::{
    Method, Request, Response, Uri,
    header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, IF_MATCH},
};
use base64ct::{Base64UrlUnpadded, Encoding};
pub use harness_protocol::Action;
use harness_protocol::{
    Call, Claims, CreateRun, SEAL_HEADER, SPACE_HEADER, SigningKey, sign, space_id, valid_id,
};
use hkdf::Hkdf;
use serde_json::Value;
use sha2::Sha256;
use std::{fmt, future::Future};

#[cfg(feature = "reqwest")]
mod native;
#[cfg(feature = "reqwest")]
pub use native::http;

/// Long enough for a slow connection. The harness accepts at most 300 seconds.
const LIFETIME_SECONDS: u64 = 60;

/// Sends one request and returns the answer, whatever its status. It must not follow redirects
/// or send a request again: the token works once.
pub trait Http {
    type Error;
    fn send(
        &self,
        request: Request<Vec<u8>>,
    ) -> impl Future<Output = Result<Response<Vec<u8>>, Self::Error>>;
}

#[derive(Debug)]
pub enum Error<E> {
    /// Refused before anything was sent.
    Invalid,
    /// No answer arrived. The request may have run: read the run to find out.
    Transport(E),
    Status(StatusCode),
    /// The answer is not a run.
    Protocol,
    /// The run exists with another goal or route.
    Terms,
}

impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Invalid => f.write_str("Invalid run request"),
            Self::Transport(error) => write!(f, "No answer from the run service: {error}"),
            Self::Status(status) => write!(f, "Run service returned {status}"),
            Self::Protocol => f.write_str("Invalid run response"),
            Self::Terms => f.write_str("Run terms changed"),
        }
    }
}
impl<E: fmt::Debug + fmt::Display> std::error::Error for Error<E> {}

/// The identity of one app in one deployment.
#[derive(Clone)]
pub struct Signer {
    app: String,
    environment: String,
    key_id: String,
    key: SigningKey,
    seal: [u8; 32],
}

impl Signer {
    /// `secret` is the Ed25519 seed. `seal` is the secret behind the run keys, and it stays when
    /// the signing key changes, or unfinished runs cannot be opened any more. Both are 32 random
    /// bytes in base64url without padding.
    pub fn new(
        app: &str,
        environment: &str,
        key_id: &str,
        secret: &str,
        seal: &str,
    ) -> Option<Self> {
        (space_id(app, "a").is_some() && valid_id(environment) && valid_id(key_id)).then_some(())?;
        Some(Self {
            app: app.into(),
            environment: environment.into(),
            key_id: key_id.into(),
            key: SigningKey::from_bytes(&secret_bytes(secret)?),
            seal: secret_bytes(seal)?,
        })
    }

    /// Every run has its own key, so that one sent key opens one run.
    fn run_key(&self, space_id: &str, run: &str) -> String {
        let mut key = [0; 32];
        Hkdf::<Sha256>::new(None, &self.seal)
            .expand_multi_info(
                &[
                    b"harness run key/",
                    space_id.as_bytes(),
                    b"/",
                    run.as_bytes(),
                ],
                &mut key,
            )
            .expect("32 bytes are a valid length");
        Base64UrlUnpadded::encode_string(&key)
    }
}

fn secret_bytes(encoded: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    let length = Base64UrlUnpadded::decode(encoded, &mut bytes).ok()?.len();
    (length == bytes.len()).then_some(bytes)
}

/// Runs of one space on one model route.
#[derive(Clone)]
pub struct Client<H> {
    http: H,
    signer: Signer,
    endpoint: String,
    space: String,
    space_id: String,
    route: String,
}

impl<H: Http> Client<H> {
    /// `endpoint` is an origin without a path, because the token covers the path that the harness
    /// sees. Plain HTTP works on the same machine only.
    pub fn new(
        http: H,
        signer: Signer,
        endpoint: &str,
        space: &str,
        route: &str,
    ) -> Result<Self, Error<H::Error>> {
        let endpoint = endpoint.trim_end_matches('/');
        let url: Uri = endpoint.parse().map_err(|_| Error::Invalid)?;
        let host = url.host().ok_or(Error::Invalid)?;
        let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        let scheme = url.scheme_str().unwrap_or_default();
        let origin = url.authority().map(|a| format!("{scheme}://{a}"));
        if !(scheme == "https" || scheme == "http" && local)
            || origin.as_deref() != Some(endpoint)
            || endpoint.contains('@')
            || !valid_id(route)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            http,
            endpoint: endpoint.into(),
            space: space.into(),
            space_id: space_id(&signer.app, space).ok_or(Error::Invalid)?,
            signer,
            route: route.into(),
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The name that the harness uses for the space, `<app>_<space>`.
    pub fn space_id(&self) -> &str {
        &self.space_id
    }

    pub fn route(&self) -> &str {
        &self.route
    }

    async fn send(
        &self,
        method: Method,
        (run, action): (&str, &str),
        version: Option<u64>,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Vec<u8>, Error<H::Error>> {
        if !valid_id(run) {
            return Err(Error::Invalid);
        }
        let path = &format!("/runs/{run}{action}");
        let call = Call {
            method: method.as_str(),
            path,
            version,
            body: &body,
        };
        let mut request = Request::builder()
            .uri(format!("{}{path}", self.endpoint))
            .header(AUTHORIZATION, format!("Bearer {}", self.token(&call)?))
            .header(SPACE_HEADER, &self.space_id)
            .header(SEAL_HEADER, self.signer.run_key(&self.space_id, run));
        if let Some(version) = version {
            request = request.header(IF_MATCH, format!("\"{version}\""));
        }
        if !body.is_empty() {
            request = request
                .header(CONTENT_TYPE, content_type)
                .header(CONTENT_LENGTH, body.len());
        }
        let request = request
            .method(method)
            .body(body)
            .map_err(|_| Error::Invalid)?;
        let response = self.http.send(request).await.map_err(Error::Transport)?;
        if !response.status().is_success() {
            return Err(Error::Status(response.status()));
        }
        Ok(response.into_body())
    }

    fn view(body: &[u8]) -> Result<Value, Error<H::Error>> {
        let view: Value = serde_json::from_slice(body).map_err(|_| Error::Protocol)?;
        if !view["version"].is_u64() || !view["run"].is_object() {
            return Err(Error::Protocol);
        }
        Ok(view)
    }

    fn token(&self, call: &Call<'_>) -> Result<String, Error<H::Error>> {
        let mut request = [0; 16];
        getrandom::fill(&mut request).map_err(|_| Error::Invalid)?;
        let issued = now();
        let claims = Claims {
            app: self.signer.app.clone(),
            environment: self.signer.environment.clone(),
            space: self.space.clone(),
            routes: [self.route.clone()].into(),
            method: call.method.into(),
            path: call.path.into(),
            body_sha256: call.body_sha256(),
            version: call.version,
            request: Base64UrlUnpadded::encode_string(&request),
            issued,
            expires: issued + LIFETIME_SECONDS,
        };
        Ok(sign(&self.signer.key, &self.signer.key_id, &claims))
    }

    /// The saved state of a run. Also the way to learn what became of a request without an answer.
    pub async fn read(&self, id: &str) -> Result<Value, Error<H::Error>> {
        let body = self
            .send(Method::GET, (id, ""), None, "", Vec::new())
            .await?;
        Self::view(&body)
    }

    /// Removes the run with its messages. Call it after the result is saved. It also succeeds
    /// when the run is gone already, so it can be repeated after a lost reply.
    pub async fn delete(&self, id: &str, version: u64) -> Result<(), Error<H::Error>> {
        let sent = self.send(Method::DELETE, (id, ""), Some(version), "", Vec::new());
        match sent.await {
            Ok(_) | Err(Error::Status(StatusCode::NOT_FOUND)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Starts a run, or returns the one that an earlier attempt with the same terms started.
    /// The harness answers `GONE` for the id of a deleted run, so that old work never starts again.
    pub async fn create_or_resume(&self, id: &str, goal: &str) -> Result<Value, Error<H::Error>> {
        let body = serde_json::to_vec(&CreateRun {
            goal: goal.into(),
            route: Some(self.route.clone()),
            background: false,
        })
        .map_err(|_| Error::Invalid)?;
        let created = self
            .send(Method::POST, (id, ""), None, "application/json", body)
            .await;
        let view = match created {
            Err(Error::Status(StatusCode::CONFLICT)) => self.read(id).await?,
            created => Self::view(&created?)?,
        };
        let run = &view["run"];
        let route = run["route"]["alias"].as_str().unwrap_or("default");
        if run["messages"][1]["content"] != goal || route != self.route {
            return Err(Error::Terms);
        }
        Ok(view)
    }

    /// Changes the run if it still has `version`.
    pub async fn act(
        &self,
        id: &str,
        action: Action,
        version: u64,
        text: &str,
    ) -> Result<Value, Error<H::Error>> {
        // It answers with a place in the inbox, not with a run.
        if action == Action::Enqueue {
            return Err(Error::Invalid);
        }
        let body = self
            .send(
                Method::POST,
                (id, &format!("/{}", action.name())),
                Some(version),
                "text/plain;charset=UTF-8",
                text.as_bytes().to_vec(),
            )
            .await?;
        Self::view(&body)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
#[cfg(target_arch = "wasm32")]
fn now() -> u64 {
    (js_sys::Date::now() / 1000.0) as u64
}
