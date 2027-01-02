//! The Cloudflare host: D1, Access and a harness behind a service binding.
#![cfg(target_arch = "wasm32")]
use platform_identity::{Host, Http, HttpRequest, HttpResponse, Unreachable};
use platform_store_d1::D1Store;
use platform_vault::{Entropy, VaultError};
use probe_app::{App, Visit};
use std::{pin::Pin, result::Result as Is, sync::OnceLock};
use worker::{
    Context, Date, Env, Error, Fetch, Fetcher, Headers, Method, Request, RequestInit,
    RequestRedirect, Response, Result, console_error, event, js_sys::Uint8Array, send::SendFuture,
};

/// Kept for the life of the isolate, because it caches the keys of the issuer.
static APP: OnceLock<App> = OnceLock::new();

struct Random;
impl Entropy for Random {
    fn fill(&self, out: &mut [u8]) -> Is<(), VaultError> {
        getrandom::fill(out).map_err(|_| VaultError::Random)
    }
}

fn outgoing(request: http::Request<Vec<u8>>) -> Result<Request> {
    let (parts, body) = request.into_parts();
    let mut init = RequestInit::new();
    init.with_method(Method::from(parts.method.to_string()))
        .with_headers(Headers::from(parts.headers))
        .with_redirect(RequestRedirect::Manual);
    if !body.is_empty() {
        init.with_body(Some(Uint8Array::from(body.as_slice()).into()));
    }
    Request::new_with_init(&parts.uri.to_string(), &init)
}
async fn incoming(mut response: Response) -> Result<http::Response<Vec<u8>>> {
    let mut answer = http::Response::new(response.bytes().await?);
    *answer.status_mut() = http::StatusCode::from_u16(response.status_code())
        .map_err(|e| Error::RustError(e.to_string()))?;
    *answer.headers_mut() = response.headers().into();
    Ok(answer)
}

struct Issuer;
impl Http for Issuer {
    fn send(
        &self,
        request: HttpRequest,
    ) -> Pin<Box<dyn Future<Output = Is<HttpResponse, Unreachable>> + Send + '_>> {
        let sent = async {
            let response = Fetch::Request(outgoing(request)?).send().await?;
            incoming(response).await
        };
        Box::pin(SendFuture::new(async {
            sent.await.map_err(|_: Error| Unreachable)
        }))
    }
}

struct Harness(Fetcher);
impl harness_client::Http for Harness {
    type Error = Error;
    async fn send(&self, request: http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>> {
        incoming(self.0.fetch_request(outgoing(request)?).await?).await
    }
}

#[event(fetch)]
async fn fetch(mut request: Request, env: Env, _: Context) -> Result<Response> {
    let db = D1Store::new(env.d1("DB")?);
    let app = match APP.get() {
        Some(app) => app,
        None => {
            // A secret and a plain value look the same from here.
            let setting = |name: &str| env.var(name).ok().map(|value| value.to_string());
            let app = App::start(&db, &Random, &setting).await;
            let app = app.map_err(|e| Error::RustError(e.to_string()))?;
            APP.get_or_init(|| app)
        }
    };
    let address = request.headers().get("cf-connecting-ip")?;
    let visit = Visit {
        host: Host {
            db: &db,
            http: &Issuer,
            entropy: &Random,
            now: i64::try_from(Date::now().as_millis() / 1_000).unwrap_or_default(),
        },
        harness: Harness(env.service("HARNESS")?),
        address: address.as_deref().unwrap_or("unknown"),
        log: &|line| console_error!("{line}"),
    };
    let mut asked = http::Request::new(request.bytes().await?);
    *asked.method_mut() = request
        .method()
        .as_ref()
        .parse()
        .map_err(|_| Error::RustError("method".into()))?;
    *asked.uri_mut() = request
        .url()?
        .as_str()
        .parse()
        .map_err(|_| Error::RustError("address".into()))?;
    *asked.headers_mut() = request.headers().into();
    let (parts, body) = app.respond(visit, asked).await.into_parts();
    Ok(Response::from_bytes(body)?
        .with_status(parts.status.as_u16())
        .with_headers(parts.headers.into()))
}
