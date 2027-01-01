use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{RngCore, rngs::OsRng};
use std::time::Instant;

pub fn endpoint(raw: &str, query: bool) -> Result<Url> {
    ensure!(
        !raw.bytes().any(|b| b <= 32 || b == 127 || b == b'\\')
            && !raw.contains('#')
            && (query || !raw.contains('?')),
        "invalid endpoint"
    );
    let authority = raw
        .split_once("://")
        .context("missing authority")?
        .1
        .split(['/', '?'])
        .next()
        .unwrap_or_default();
    let url = Url::parse(raw)?;
    let loopback = match url.host_str() {
        Some("127.0.0.1") => authority.split(':').next() == Some("127.0.0.1"),
        Some("[::1]") => authority.starts_with("[::1]"),
        _ => false,
    };
    ensure!(
        !authority.is_empty()
            && !authority.contains('@')
            && url.has_host()
            && (url.scheme() == "https" || url.scheme() == "http" && loopback),
        "expected HTTPS or numeric loopback"
    );
    Ok(url)
}

#[derive(Clone, PartialEq, serde::Serialize)]
struct Settings {
    resource: String,
    issuer: String,
    authorize: String,
    token: String,
    redirect: String,
    client_id: String,
    scope: String,
}
impl Settings {
    fn parse(policy: &V) -> Result<Self> {
        let o = &policy["oauth"];
        let field = |k: &str| -> Result<String> { Ok(string(&o[k])?.into()) };
        let s = Self {
            resource: string(&policy["url"])?.into(),
            issuer: field("issuer")?,
            authorize: field("authorization_endpoint")?,
            token: field("token_endpoint")?,
            redirect: field("redirect_uri")?,
            client_id: field("client_id")?,
            scope: o.get("scope").map(string).transpose()?.unwrap_or("").into(),
        };
        for raw in [&s.resource, &s.issuer, &s.redirect] {
            endpoint(raw, false)?;
        }
        endpoint(&s.authorize, true)?;
        endpoint(&s.token, true)?;
        ensure!(!s.client_id.is_empty());
        Ok(s)
    }
}
pub struct OAuthToken {
    settings: Settings,
    secret: String,
    expires: Instant,
    nonce: String,
}
impl OAuthToken {
    pub fn authorization_header(&self, policy: &V) -> Result<String> {
        ensure!(
            Settings::parse(policy)? == self.settings,
            "different MCP resource or client"
        );
        ensure!(Instant::now() < self.expires, "expired OAuth token");
        Ok(format!("Bearer {}", self.secret))
    }
    pub fn approval_binding(&self, key: &[u8]) -> String {
        sign(
            key,
            &encode(&json!([
                "mcp-oauth-token-v1",
                self.settings,
                self.secret,
                self.nonce
            ])),
        )
    }
}
pub struct Authorization {
    pub url: Url,
    settings: Settings,
    require_issuer: bool,
    state: String,
    verifier: Option<String>,
    expires: Instant,
}
fn random() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
async fn fetch(raw: &str, form: Option<&[(&str, &str)]>) -> Result<V> {
    let url = endpoint(raw, true)?;
    let c = client()?;
    let req = match form {
        Some(f) => c.post(url).form(f),
        None => c.get(url),
    };
    let response = req
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("OAuth endpoint unavailable"))?;
    ensure!(
        response.status().is_success(),
        "OAuth endpoint returned HTTP {}",
        response.status()
    );
    ensure!(
        response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json")),
        "expected JSON"
    );
    let doc = read(response, 65536).await?;
    ensure!(doc.is_object());
    Ok(doc)
}
pub async fn begin(policy: &V) -> Result<Authorization> {
    ensure!(policy.get("token_env").is_none());
    let s = Settings::parse(policy)?;
    let o = &policy["oauth"];
    let r = fetch(string(&o["resource_metadata_url"])?, None).await?;
    ensure!(
        r["resource"] == s.resource
            && r["authorization_servers"]
                .as_array()
                .is_some_and(|a| a.contains(&o["issuer"])),
        "resource metadata mismatch"
    );
    let m = fetch(string(&o["authorization_metadata_url"])?, None).await?;
    for key in ["issuer", "authorization_endpoint", "token_endpoint"] {
        ensure!(m[key] == o[key], "issuer metadata mismatch")
    }
    ensure!(
        m["code_challenge_methods_supported"]
            .as_array()
            .is_some_and(|a| a.contains(&json!("S256"))),
        "S256 required"
    );
    let state = random();
    let verifier = random();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    let mut url = endpoint(&s.authorize, true)?;
    let params = [
        ("response_type", "code"),
        ("client_id", &s.client_id),
        ("redirect_uri", &s.redirect),
        ("resource", &s.resource),
        ("state", &state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ];
    ensure!(
        url.query_pairs().count() <= 32
            && url
                .query_pairs()
                .all(|(k, _)| k != "scope" && !params.iter().any(|(key, _)| k == *key)),
        "reserved authorization query"
    );
    url.query_pairs_mut().extend_pairs(params);
    if !s.scope.is_empty() {
        url.query_pairs_mut().append_pair("scope", &s.scope);
    }
    Ok(Authorization {
        url,
        settings: s,
        state,
        verifier: Some(verifier),
        require_issuer: m["authorization_response_iss_parameter_supported"] == true,
        expires: Instant::now() + Duration::from_secs(600),
    })
}
impl Authorization {
    pub async fn complete(&mut self, raw: &str) -> Result<OAuthToken> {
        let s = &self.settings;
        ensure!(
            raw.len() <= 16384 && raw.split('?').next() == Some(&s.redirect),
            "wrong callback"
        );
        let callback = endpoint(raw, true)?;
        let pairs: Vec<_> = callback.query_pairs().collect();
        ensure!(pairs.len() <= 16);
        let one = |key: &str| -> Result<Option<&str>> {
            let mut vals = pairs.iter().filter(|(k, _)| k == key);
            let v = vals.next();
            ensure!(vals.next().is_none(), "duplicate callback parameter");
            Ok(v.map(|(_, v)| v.as_ref()))
        };
        ensure!(
            same(one("state")?.unwrap_or_default(), &self.state),
            "state mismatch"
        );
        let issuer = one("iss")?;
        ensure!(
            (issuer.is_none() && !self.require_issuer) || issuer == Some(&s.issuer),
            "issuer mismatch"
        );
        let code = one("code")?;
        ensure!(code.is_some() != one("error")?.is_some());
        let verifier = self.verifier.take().context("authorization already used")?;
        ensure!(Instant::now() < self.expires);
        let code = code.context("authorization denied")?;
        ensure!(!code.is_empty() && !code.bytes().any(|b| b <= 32 || b == 127));
        let response = fetch(
            &s.token,
            Some(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("client_id", &s.client_id),
                ("redirect_uri", &s.redirect),
                ("resource", &s.resource),
                ("code_verifier", &verifier),
            ]),
        )
        .await?;
        let secret = string(&response["access_token"])?;
        let ttl = response["expires_in"]
            .as_u64()
            .context("invalid lifetime")?;
        ensure!(
            (1..=8192).contains(&secret.len())
                && secret
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._~+/=-".contains(&b))
                && string(&response["token_type"])?.eq_ignore_ascii_case("bearer")
                && (1..=2147483647).contains(&ttl)
                && response.get("error").is_none(),
            "invalid bearer token"
        );
        ensure!(
            response.get("resource").is_none_or(|r| r == &s.resource),
            "token for another resource"
        );
        Ok(OAuthToken {
            settings: s.clone(),
            secret: secret.into(),
            expires: Instant::now() + Duration::from_secs(ttl),
            nonce: random(),
        })
    }
}
