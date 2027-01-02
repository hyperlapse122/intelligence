//! Checks of the tokens of the one issuer of a deployment.
use crate::{Error, Host, HttpRequest, Secret};
use futures_util::future::{FutureExt, Shared};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use serde::Deserialize;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The one source of sign-ins of a deployment. Tokens of any other are refused.
#[derive(Debug)]
pub enum Issuer {
    /// Cloudflare Access, for the personal deployment. It has two applications, because the token
    /// of an app and a browser sign-in look the same to us. Managed OAuth is on for `api` only.
    Access {
        /// Such as `team.cloudflareaccess.com`.
        team: String,
        /// The audience tag of the web hostname.
        web: String,
        /// The audience tag of the API hostname.
        api: String,
    },
    /// Microsoft Entra ID, for the company deployment.
    Entra {
        /// The id of the tenant, never `common`.
        tenant: String,
        /// The client id of the API, which is the audience of access tokens.
        api: String,
        /// The delegated scope that an app needs.
        scope: String,
        /// The client id of the web sign-in, which is the audience of ID tokens.
        web: String,
        secret: Secret,
        /// The registered address that ends a web sign-in.
        redirect: String,
    },
}
/// Where a request came in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Door<'a> {
    Web,
    Api,
    /// The way back from the issuer, with the nonce that this sign-in sent.
    Callback(&'a str),
}
/// A token proved this subject.
pub(crate) struct Proof {
    pub subject: String,
    /// Seconds since 1970.
    pub until: i64,
}

#[derive(Deserialize)]
struct Claims {
    exp: i64,
    iat: Option<i64>,
    nbf: Option<i64>,
    nonce: Option<String>,
    sub: Option<String>,
    tid: Option<String>,
    oid: Option<String>,
    scp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// Clocks of the issuer and the host may differ by this many seconds.
const SKEW: i64 = 30;
/// A key that the issuer withdraws stops working here after this many seconds.
const KEYS_LAST: i64 = 3_600;
/// The issuer is asked for its keys at most once in this many seconds, whatever it answers. Anyone
/// can send a token with a made-up key id, and it must not cause more.
const KEYS_PAUSE: i64 = 60;

/// An answer that every request waits for. None of them owns it: when the one that asked goes away,
/// the next one goes on with the same answer.
type Answer = Shared<Pin<Box<dyn Future<Output = Result<Arc<JwkSet>, Error>> + Send>>>;
#[derive(Default)]
struct Known {
    /// The last good answer, and when it was asked for.
    keys: Option<(Arc<JwkSet>, i64)>,
    asked: Option<(Answer, i64)>,
}
/// The public keys of the issuer.
#[derive(Default)]
pub(crate) struct Keys(Mutex<Known>);
impl Keys {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    async fn find(&self, host: &Host<'_>, url: &str, kid: &str) -> Result<DecodingKey, Error> {
        let key = |set: &JwkSet| DecodingKey::from_jwk(set.find(kid)?).ok();
        let (answer, at) = {
            let mut known = self.known();
            if let Some((set, at)) = &known.keys
                && host.now - at < KEYS_LAST
                && let Some(key) = key(set)
            {
                return Ok(key);
            }
            match &known.asked {
                Some((answer, at)) if host.now - at < KEYS_PAUSE => (answer.clone(), *at),
                _ => {
                    let answer = ask(host, url)?.boxed().shared();
                    known.asked = Some((answer.clone(), host.now));
                    (answer, host.now)
                }
            }
        };
        let set = answer.await?;
        let found = key(&set).ok_or(Error::SignIn("key"));
        self.known().keys = Some((set, at));
        found
    }
}
fn ask(
    host: &Host<'_>,
    url: &str,
) -> Result<impl Future<Output = Result<Arc<JwkSet>, Error>> + Send + 'static, Error> {
    let broken = Error::Issuer("keys");
    let mut request = HttpRequest::new(Vec::new());
    *request.uri_mut() = url.parse().map_err(|_| broken.clone())?;
    let response = host.http.send(request);
    Ok(async move {
        let response = response.await.map_err(|_| broken.clone())?;
        if response.status().as_u16() != 200 {
            return Err(broken);
        }
        let set = serde_json::from_slice(response.body()).map_err(|_| broken)?;
        Ok(Arc::new(set))
    })
}

impl Issuer {
    pub(crate) fn check(&self) -> Result<(), Error> {
        let no = |why| Err(Error::Settings(why));
        match self {
            Self::Access { team, web, api } => {
                if !team.ends_with(".cloudflareaccess.com") || team.contains('/') {
                    return no("the team is a hostname of cloudflareaccess.com");
                }
                if web.is_empty() || api.is_empty() {
                    return no("name both Access applications");
                }
                // With one audience a stolen app token would open a web session.
                if web == api {
                    return no("the web and API hostnames need an Access application each");
                }
            }
            Self::Entra {
                tenant,
                api,
                scope,
                web,
                secret,
                redirect,
            } => {
                let guid = |b: u8| b.is_ascii_hexdigit() || b == b'-';
                if tenant.len() != 36 || !tenant.bytes().all(guid) {
                    return no("the tenant is an id, not a name");
                }
                if [api, scope, web, redirect].iter().any(|v| v.is_empty())
                    || secret.expose().is_empty()
                {
                    return no("name the client, the secret, the API, its scope and the redirect");
                }
            }
        }
        Ok(())
    }
    pub(crate) fn url(&self) -> String {
        match self {
            Self::Access { team, .. } => format!("https://{team}"),
            Self::Entra { tenant, .. } => {
                format!("https://login.microsoftonline.com/{tenant}/v2.0")
            }
        }
    }
    fn keys_url(&self) -> String {
        match self {
            Self::Access { team, .. } => format!("https://{team}/cdn-cgi/access/certs"),
            Self::Entra { tenant, .. } => {
                format!("https://login.microsoftonline.com/{tenant}/discovery/v2.0/keys")
            }
        }
    }

    /// The person that a token proves. The reasons of a refusal are for the log of the host.
    pub(crate) async fn verify(
        &self,
        host: &Host<'_>,
        keys: &Keys,
        door: Door<'_>,
        token: Option<&str>,
    ) -> Result<Proof, Error> {
        let no = |why| Err(Error::SignIn(why));
        let token = token.ok_or(Error::SignIn("no token"))?;
        let audience = match (self, door) {
            (Self::Access { web, .. }, Door::Web) => web,
            (Self::Access { api, .. } | Self::Entra { api, .. }, Door::Api) => api,
            (Self::Entra { web, .. }, Door::Callback(_)) => web,
            _ => return no("no such sign-in here"),
        };
        let header = decode_header(token).map_err(|_| Error::SignIn("not a token"))?;
        let kid = header.kid.ok_or(Error::SignIn("no key id"))?;
        // Before the keys, so another algorithm never asks the issuer.
        if header.alg != Algorithm::RS256 {
            return no("algorithm");
        }
        let key = keys.find(host, &self.keys_url(), &kid).await?;
        let mut rules = Validation::new(Algorithm::RS256);
        rules.set_issuer(&[self.url()]);
        rules.set_audience(&[audience]);
        rules.set_required_spec_claims(&["exp", "iss", "aud"]);
        // Checked below with the clock of the host.
        rules.validate_exp = false;
        let claims = decode::<Claims>(token, &key, &rules);
        let claims = claims
            .map_err(|_| Error::SignIn("signature, issuer or audience"))?
            .claims;
        let early = |at: Option<i64>| at.is_some_and(|at| at > host.now.saturating_add(SKEW));
        if claims.exp <= host.now.saturating_sub(SKEW) || early(claims.nbf) || early(claims.iat) {
            return no("time");
        }
        let subject = match self {
            Self::Access { .. } => {
                // `org` is the session of the whole Access team.
                if claims.kind.as_deref() != Some("app") {
                    return no("kind of token");
                }
                claims.sub
            }
            Self::Entra { tenant, scope, .. } => {
                if claims.tid.as_ref() != Some(tenant) {
                    return no("tenant");
                }
                match door {
                    Door::Callback(nonce) => {
                        if claims.nonce.as_deref() != Some(nonce) {
                            return no("nonce");
                        }
                    }
                    // A token of an app without a person has roles and no scope.
                    _ => {
                        let scopes = claims.scp.unwrap_or_default();
                        if !scopes.split(' ').any(|s| s == scope) {
                            return no("scope");
                        }
                    }
                }
                claims.oid
            }
        };
        // The token of a service has an empty subject.
        let subject = subject.filter(|s| !s.is_empty());
        Ok(Proof {
            subject: subject.ok_or(Error::SignIn("no person"))?,
            until: claims.exp,
        })
    }
}
