//! The authorization code flow with PKCE, for the web sign-in at Entra ID.
use crate::{Error, Host, HttpRequest, HttpResponse, Issuer, Secret, Unreachable, secret::digest};
use openidconnect::{
    AsyncHttpClient, AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken,
    EndpointNotSet, EndpointSet, IssuerUrl, JsonWebKeySet, Nonce, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, RequestTokenError, Scope, TokenUrl,
    core::{CoreAuthenticationFlow, CoreClient},
};
use std::pin::Pin;

/// State, nonce and verifier come from the secret in the cookie of the browser, so the database
/// keeps none of them.
pub(crate) fn state(secret: &str) -> String {
    digest("state", secret)
}
pub(crate) fn nonce(secret: &str) -> String {
    digest("nonce", secret)
}
fn verifier(secret: &str) -> PkceCodeVerifier {
    PkceCodeVerifier::new(digest("pkce", secret))
}

type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointSet,
    EndpointNotSet,
>;
fn client(issuer: &Issuer) -> Result<Client, Error> {
    let Issuer::Entra {
        tenant,
        web,
        secret,
        redirect,
        ..
    } = issuer
    else {
        return Err(Error::Forbidden("issuer"));
    };
    let wrong = |_| Error::Settings("an address of the issuer");
    let base = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0");
    // `Issuer::verify` checks the ID token, so this client needs no keys.
    Ok(CoreClient::new(
        ClientId::new(web.clone()),
        IssuerUrl::new(issuer.url()).map_err(wrong)?,
        JsonWebKeySet::default(),
    )
    .set_client_secret(ClientSecret::new(secret.expose().into()))
    .set_auth_type(AuthType::RequestBody)
    .set_auth_uri(AuthUrl::new(format!("{base}/authorize")).map_err(wrong)?)
    .set_token_uri(TokenUrl::new(format!("{base}/token")).map_err(wrong)?)
    .set_redirect_uri(RedirectUrl::new(redirect.clone()).map_err(wrong)?))
}

pub(crate) fn url(issuer: &Issuer, secret: &str) -> Result<Secret, Error> {
    let (state, nonce) = (state(secret), nonce(secret));
    let (url, _, _) = client(issuer)?
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            || CsrfToken::new(state),
            || Nonce::new(nonce),
        )
        // Entra sends `oid` only with it.
        .add_scope(Scope::new("profile".into()))
        .set_pkce_challenge(PkceCodeChallenge::from_code_verifier_sha256(&verifier(
            secret,
        )))
        .url();
    Ok(Secret::new(url))
}

struct Sender<'a>(&'a Host<'a>);
impl<'c> AsyncHttpClient<'c> for Sender<'_> {
    type Error = Unreachable;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, Unreachable>> + Send + 'c>>;
    fn call(&'c self, request: HttpRequest) -> Self::Future {
        self.0.http.send(request)
    }
}

/// Exchanges the code for an ID token, which is not checked yet. Errors of the library can quote the
/// answer of the issuer, so none goes further.
pub(crate) async fn redeem(
    host: &Host<'_>,
    issuer: &Issuer,
    secret: &str,
    code: &str,
) -> Result<Secret, Error> {
    let client = client(issuer)?;
    let answer = client
        .exchange_code(AuthorizationCode::new(code.into()))
        .set_pkce_verifier(verifier(secret))
        .request_async(&Sender(host))
        .await
        .map_err(|error| match error {
            RequestTokenError::ServerResponse(_) => Error::SignIn("code"),
            _ => Error::Issuer("code"),
        })?;
    let token = answer.extra_fields().id_token();
    let token = token.ok_or(Error::Issuer("no ID token"))?;
    Ok(Secret::new(token.to_string()))
}
