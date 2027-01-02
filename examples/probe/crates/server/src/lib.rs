//! The native host: PostgreSQL, Entra ID and a harness behind an address.
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use platform_identity::{Host, Http, HttpRequest, HttpResponse, Unreachable};
use platform_store::sql::Dialect;
use platform_store_postgres::PgStore;
use platform_vault::{Entropy, VaultError};
use probe_app::{App, Visit};
use std::{
    env,
    error::Error,
    pin::Pin,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// A note of 10,000 characters fits, also with every character escaped.
const LARGEST: usize = 200_000;

pub struct Random;
impl Entropy for Random {
    fn fill(&self, out: &mut [u8]) -> Result<(), VaultError> {
        getrandom::fill(out).map_err(|_| VaultError::Random)
    }
}

struct Issuer(reqwest::Client);
impl Http for Issuer {
    fn send(
        &self,
        request: HttpRequest,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, Unreachable>> + Send + '_>> {
        Box::pin(async move {
            let request = request.try_into().map_err(|_| Unreachable)?;
            let answer = self.0.execute(request).await.map_err(|_| Unreachable)?;
            let status = answer.status();
            let headers = answer.headers().clone();
            let body = answer.bytes().await.map_err(|_| Unreachable)?;
            let mut response = HttpResponse::new(body.to_vec());
            *response.status_mut() = status;
            *response.headers_mut() = headers;
            Ok(response)
        })
    }
}

struct Server {
    app: App,
    db: PgStore,
    entropy: &'static dyn Entropy,
    issuer: Issuer,
    harness: reqwest::Client,
}

async fn answer(State(server): State<Arc<Server>>, request: Request) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, LARGEST).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    // The ingress adds the address that it saw at the end. The rest is what the visitor claims.
    let forwarded = parts.headers.get_all("x-forwarded-for").iter().next_back();
    let forwarded = forwarded.and_then(|v| v.to_str().ok());
    let address = forwarded.and_then(|v| v.rsplit(',').next());
    let address = address.unwrap_or("unknown").trim().to_owned();
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let visit = Visit {
        host: Host {
            db: &server.db,
            http: &server.issuer,
            entropy: server.entropy,
            now: now.map_or(0, |t| t.as_secs().cast_signed()),
        },
        harness: server.harness.clone(),
        address: &address,
        log: &|line| eprintln!("{line}"),
    };
    let request = Request::from_parts(parts, body.to_vec());
    server.app.respond(visit, request).await.map(Body::from)
}

/// `schema postgres` and `schema d1` print the statements that create the database. Without an
/// argument it serves.
pub async fn run(entropy: &'static dyn Entropy) -> Result<(), Box<dyn Error>> {
    let arguments: Vec<_> = env::args().skip(1).collect();
    let dialect = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => None,
        ["schema", "postgres"] => Some(Dialect::Postgres),
        ["schema", "d1"] => Some(Dialect::Sqlite),
        _ => return Err("usage: probe-server [schema postgres|d1]".into()),
    };
    if let Some(dialect) = dialect {
        print!("{}", probe_app::schema(dialect));
        return Ok(());
    }
    let db = PgStore::connect(&env::var("DATABASE_URL")?, 8).await?;
    let app = App::start(&db, entropy, &|name| env::var(name).ok()).await?;
    let issuer = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let server = Server {
        app,
        db,
        entropy,
        issuer: Issuer(issuer),
        harness: harness_client::http()?,
    };
    let listener = tokio::net::TcpListener::bind(env::var("BIND")?).await?;
    println!("listening on {}", listener.local_addr()?);
    let router = Router::new().fallback(answer).with_state(Arc::new(server));
    Ok(axum::serve(listener, router).await?)
}
