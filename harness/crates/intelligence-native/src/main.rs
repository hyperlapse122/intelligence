mod artifacts;
mod tools;
mod trace;

use std::{
    collections::BTreeMap,
    env,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use harness_protocol::{
    Action, Call, CreateRun, MAX_BODY_BYTES, SEAL_HEADER, SPACE_HEADER, valid_id,
};
use intelligence_core::{
    Command, Effect, Run, Status,
    trace::{TraceId, TraceResult},
};
use intelligence_core::{provider::Provider, routing::Catalog, space::revision};
use intelligence_database::{
    access::{Access, Denied, Registry},
    orm::{DatabaseConnection, DbErr, TransactionTrait},
    runs::{Created, Removed, Runs, Saved, Unreadable, expire},
    seal::Seal,
    service_store::Store,
};
use reqwest::{Client, Url};
use serde::Serialize;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use tools::CallError;

/// How often abandoned runs are removed. They are unreadable through the API at once.
const EXPIRE_EVERY: Duration = Duration::from_secs(300);

#[derive(Clone)]
struct App {
    db: DatabaseConnection,
    http: Client,
    environment: String,
    providers: BTreeMap<Provider, Upstream>,
    catalog: Catalog,
    embedding_model: Option<String>,
    search: Option<Url>,
    browse_hosts: Vec<String>,
    artifacts: artifacts::Artifacts,
}

#[derive(Clone)]
struct Upstream {
    address: Url,
    key: String,
}

#[derive(Serialize)]
struct RunView {
    version: i64,
    run: Run,
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<DbErr> for ApiError {
    fn from(_: DbErr) -> Self {
        Self(
            StatusCode::SERVICE_UNAVAILABLE,
            "Storage unavailable".into(),
        )
    }
}

impl From<Unreadable> for ApiError {
    fn from(unreadable: Unreadable) -> Self {
        match unreadable {
            Unreadable::Key => Self(StatusCode::FORBIDDEN, "Wrong run key".into()),
            Unreadable::Storage(error) => error.into(),
        }
    }
}

fn required(name: &str) -> Result<String, String> {
    env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} is required"))
}

/// An accepted caller with the key of the run, unless it is a background run.
#[derive(Clone)]
struct Caller {
    access: Access,
    seal: Option<Arc<Seal>>,
}

impl Caller {
    fn runs<'a>(&'a self, db: &'a DatabaseConnection) -> Runs<'a, DatabaseConnection> {
        Runs::of(db, &self.access)
    }
    fn seal(&self) -> Option<&Seal> {
        self.seal.as_deref()
    }
}

/// Reads the request, lets the registry accept it once and hands the caller to the handler.
async fn admit(State(app): State<App>, request: Request, next: Next) -> Result<Response, ApiError> {
    let (mut parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|_| ApiError(StatusCode::PAYLOAD_TOO_LARGE, "Request too large".into()))?;
    let version = parts
        .headers
        .contains_key(header::IF_MATCH)
        .then(|| expected_version(&parts.headers))
        .transpose()?;
    let access = Registry {
        db: &app.db,
        environment: &app.environment,
    }
    .admit(
        parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default(),
        parts.headers.get(SPACE_HEADER).map(|v| v.as_bytes()),
        &Call {
            method: parts.method.as_str(),
            path: parts.uri.path_and_query().map_or("", |path| path.as_str()),
            version: version.map(i64::cast_unsigned),
            body: &body,
        },
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |now| now.as_secs()),
    )
    .await?;
    let seal = match parts.headers.get(SEAL_HEADER) {
        None => None,
        Some(header) => Some(
            header
                .to_str()
                .ok()
                .and_then(Seal::parse)
                .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "Invalid run key".into()))?,
        ),
    };
    parts.extensions.insert(Caller {
        access,
        seal: seal.map(Arc::new),
    });
    Ok(next.run(Request::from_parts(parts, body.into())).await)
}

impl From<Denied> for ApiError {
    fn from(denied: Denied) -> Self {
        match denied {
            Denied::Unauthorized => Self(StatusCode::UNAUTHORIZED, "Invalid app token".into()),
            Denied::Mismatch => Self(StatusCode::FORBIDDEN, "Workspace owner mismatch".into()),
            Denied::Storage(error) => error.into(),
        }
    }
}

fn validate_run_id(id: &str) -> Result<(), ApiError> {
    if !valid_id(id) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "Invalid run ID".into()));
    }
    Ok(())
}

fn endpoint(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|error| error.to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "Expected an HTTP or HTTPS service URL without credentials or a fragment".into(),
        );
    }
    Ok(url)
}

/// The address and the key of a provider that a route names. Never repeats either in an error.
fn upstream(provider: Provider) -> Result<Upstream, String> {
    let (address, key) = match provider {
        Provider::Anthropic => ("ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY"),
        Provider::OpenRouter => ("OPENROUTER_BASE_URL", "OPENROUTER_API_KEY"),
    };
    let base = env::var(address).ok().filter(|value| !value.is_empty());
    let base = base.as_deref().unwrap_or(provider.address());
    let url = Url::parse(&format!("{}/", base.trim_end_matches('/')))
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| format!("{address} must be an HTTPS URL without credentials or a query"))?;
    Ok(Upstream {
        address: url,
        key: required(key)?,
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let environment = required("INTELLIGENCE_ENVIRONMENT")?;
    let catalog = Catalog::load(&required("MODEL_ROUTES")?)?;
    let embedding_model = env::var("INTELLIGENCE_EMBEDDING_MODEL")
        .ok()
        .filter(|model| !model.is_empty());
    let mut providers = BTreeMap::new();
    for provider in catalog
        .providers()
        .into_iter()
        .chain(embedding_model.is_some().then_some(Provider::OpenRouter))
    {
        providers.insert(provider, upstream(provider)?);
    }
    let search = env::var("INTELLIGENCE_SEARCH_URL")
        .ok()
        .map(|value| endpoint(&value))
        .transpose()?;
    let browse_hosts = env::var("INTELLIGENCE_BROWSE_HOSTS")
        .unwrap_or_default()
        .split(',')
        .map(|host| host.trim().to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect();
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()?;
    let artifacts = artifacts::Artifacts::from_env()?;
    let db = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&required("DATABASE_URL")?)
        .await?;
    intelligence_database::native(&db).await?;

    let connection = intelligence_database::postgres_connection(&db);
    tokio::spawn({
        let db = connection.clone();
        async move {
            let mut interval = tokio::time::interval(EXPIRE_EVERY);
            loop {
                interval.tick().await;
                if expire(&db).await.is_err() {
                    eprintln!("Cannot remove abandoned runs");
                }
            }
        }
    });
    let app = App {
        artifacts,
        db: connection,
        http,
        environment,
        providers,
        catalog,
        embedding_model,
        search,
        browse_hosts,
    };
    let router = Router::new()
        .route("/runs/{id}", post(create).get(read).delete(remove))
        .route("/runs/{id}/{action}", post(advance))
        .route_layer(axum::middleware::from_fn_with_state(app.clone(), admit))
        .route("/healthz", get(|| async { StatusCode::NO_CONTENT }))
        .route("/readyz", get(ready))
        .layer(axum::middleware::from_fn(trace::request))
        .with_state(app);
    let bind = env::var("INTELLIGENCE_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(bind).await?;
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut signal) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = signal.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn expected_version(headers: &HeaderMap) -> Result<i64, ApiError> {
    let value = headers.get(header::IF_MATCH).ok_or_else(|| {
        ApiError(
            StatusCode::PRECONDITION_REQUIRED,
            "If-Match is required".into(),
        )
    })?;
    value.to_str().ok().and_then(revision).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "If-Match must be a quoted version".into(),
        )
    })
}

fn run_response(status: StatusCode, version: i64, run: Run) -> Response {
    (
        status,
        [
            (header::ETAG, format!("\"{version}\"")),
            (header::CACHE_CONTROL, "no-store".into()),
        ],
        Json(RunView { version, run }),
    )
        .into_response()
}

async fn ready(State(app): State<App>) -> Result<StatusCode, ApiError> {
    app.db.ping().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn create(
    State(app): State<App>,
    Path(id): Path<String>,
    Extension(caller): Extension<Caller>,
    Json(input): Json<CreateRun>,
) -> Result<Response, ApiError> {
    validate_run_id(&id)?;
    if caller.seal.is_some() == input.background {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Send a run key, or ask for a background run".into(),
        ));
    }
    let mut run = Run::new(input.goal).map_err(|error| ApiError(StatusCode::BAD_REQUEST, error))?;
    run.route = Some(
        app.catalog
            .select(caller.access.caller(), input.route.as_deref())
            .ok_or_else(|| ApiError(StatusCode::FORBIDDEN, "Model route denied".into()))?,
    );
    match caller
        .runs(&app.db)
        .create(&id, caller.seal(), &run, None)
        .await?
    {
        Created::New => Ok(run_response(StatusCode::CREATED, 0, run)),
        Created::Exists => Err(ApiError(StatusCode::CONFLICT, "Run already exists".into())),
        Created::Deleted => Err(ApiError(StatusCode::GONE, "Run was deleted".into())),
    }
}

async fn load(app: &App, caller: &Caller, id: &str) -> Result<Saved, ApiError> {
    validate_run_id(id)?;
    caller
        .runs(&app.db)
        .load(id, caller.seal())
        .await?
        .ok_or_else(not_found)
}

async fn read(
    State(app): State<App>,
    Path(id): Path<String>,
    Extension(caller): Extension<Caller>,
) -> Result<Response, ApiError> {
    let saved = load(&app, &caller, &id).await?;
    Ok(run_response(StatusCode::OK, saved.version, saved.run))
}

async fn remove(
    State(app): State<App>,
    Path(id): Path<String>,
    Extension(caller): Extension<Caller>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let expected = expected_version(&headers)?;
    validate_run_id(&id)?;
    let runs = caller.runs(&app.db);
    // Only for the key. A run that is over may still wait for the end of its deletion.
    runs.load(&id, caller.seal()).await?;
    match runs.delete(&id, expected).await? {
        Removed::Run | Removed::Turn { .. } => Ok(StatusCode::NO_CONTENT),
        Removed::Changed => Err(version_changed()),
        Removed::Missing => Err(not_found()),
    }
}

struct Advance {
    id: String,
    action: Action,
    caller: Caller,
    trace: TraceId,
    headers: HeaderMap,
    body: axum::body::Bytes,
}

async fn advance(
    State(app): State<App>,
    Path((id, action)): Path<(String, Action)>,
    Extension(caller): Extension<Caller>,
    Extension(trace): Extension<TraceId>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let streams = action == Action::Step
        && headers
            .get(header::ACCEPT)
            .is_some_and(|v| v == "application/x-ndjson");
    let request = Advance {
        id,
        action,
        caller,
        trace,
        headers,
        body,
    };
    if !streams {
        // A caller that disconnects drops this future, but the answer of the model must be saved.
        let work = tokio::spawn(async move { app.advance(request, None).await });
        return work.await.unwrap_or_else(|_| {
            Err(ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Request failed".into(),
            ))
        });
    }
    expected_version(&request.headers)?;
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(128);
    tokio::spawn(async move {
        let status = match app.advance(request, Some(&tx)).await {
            Ok(r) => r.status(),
            Err(e) => e.0,
        };
        let _ = tx
            .send(format!("{}\n", json!({"status":status.as_u16()})))
            .await;
    });
    let events = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|v| (Ok::<_, std::convert::Infallible>(v), rx))
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        axum::body::Body::from_stream(events),
    )
        .into_response())
}

fn not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "Run not found".into())
}
fn version_changed() -> ApiError {
    ApiError(
        StatusCode::PRECONDITION_FAILED,
        "Run version changed".into(),
    )
}
fn conflict(error: impl Into<String>) -> ApiError {
    ApiError(StatusCode::CONFLICT, error.into())
}
fn text(body: &[u8]) -> Result<String, ApiError> {
    String::from_utf8(body.to_vec())
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "Expected UTF-8 text".into()))
}

impl App {
    async fn advance(
        &self,
        request: Advance,
        sink: Option<&tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Response, ApiError> {
        let Advance {
            id,
            action,
            caller,
            trace,
            headers,
            body,
        } = request;
        let runs = caller.runs(&self.db);
        if action == Action::Enqueue {
            if !load(self, &caller, &id).await?.run.accepts_message() {
                return Err(conflict("Run closed"));
            }
            let msg: intelligence_core::Incoming = serde_json::from_slice(&body)
                .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "Invalid message".into()))?;
            let position = runs
                .inbox()
                .enqueue(&id, &msg.message_id, &msg.content, caller.seal())
                .await?
                .ok_or_else(|| {
                    conflict("Run is over, or the message is invalid, conflicting or too much")
                })?;
            return Ok((StatusCode::ACCEPTED, Json(json!({"position":position}))).into_response());
        }
        let expected = expected_version(&headers)?;
        let Saved {
            version, mut run, ..
        } = load(self, &caller, &id).await?;
        if matches!(run.status, Status::Running) {
            return Err(conflict("Run is busy"));
        }
        if expected != version {
            return Err(version_changed());
        }
        if matches!(action, Action::Approve | Action::Step | Action::Steer)
            && !self.catalog.check(caller.access.caller(), &mut run)
        {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                "Model route changed or denied".into(),
            ));
        }
        let command = match action {
            Action::Step => return self.step(&caller, &trace, &id, version, run, sink).await,
            Action::Enqueue => unreachable!(),
            Action::Steer => Command::Steer {
                instruction: text(&body)?,
            },
            Action::Compact => Command::Compact,
            Action::Approve => Command::Approve,
            Action::Reject => Command::Reject,
            Action::Receipt => Command::Receipt {
                output: text(&body)?,
            },
            Action::Cancel => Command::Cancel,
            Action::Retry => Command::Retry,
        };
        run.apply(command).map_err(conflict)?;
        let next = runs
            .edit(&id, version, caller.seal(), &run)
            .await?
            .ok_or_else(|| conflict("Run changed or a step is in progress"))?;
        Ok(run_response(StatusCode::OK, next, run))
    }

    /// Claims the pending effect, performs it without a database connection and saves the result.
    async fn step(
        &self,
        caller: &Caller,
        trace: &TraceId,
        id: &str,
        version: i64,
        mut run: Run,
        sink: Option<&tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Response, ApiError> {
        if sink.is_some() && !run.can_stream() {
            return Err(conflict("Requires text-only route"));
        }
        let (runs, seal) = (caller.runs(&self.db), caller.seal());
        if let Some(text) = runs.inbox().next(id, run.inbox_cursor, seal).await? {
            run.deliver(text);
        }
        let effect = run
            .effect()
            .ok_or_else(|| conflict("Run has no pending step"))?;
        let claim = runs
            .claim(id, version, seal, &run)
            .await?
            .ok_or_else(|| conflict("Run changed or a step is in progress"))?;
        let started = std::time::Instant::now();
        let (kind, result, write) = match effect {
            Effect::Model { body } => {
                let target = run.target().expect("checked route");
                let result = match self.complete(trace, body, target, sink).await {
                    Ok(response) => Ok(Command::Model { response }),
                    Err(CallError::Lost) => Ok(Command::Lose),
                    Err(CallError::Failed(error)) => Err(error),
                };
                ("model", result, None)
            }
            Effect::Tool {
                name, arguments, ..
            } => {
                let store = Store::new(&self.db, &caller.access);
                match self
                    .tool(trace, &store, (id, version), &name, arguments)
                    .await
                {
                    Ok((output, write)) => ("tool", Ok(Command::Tool { output }), write),
                    Err(error) => ("tool", Err(error), None),
                }
            }
        };
        let lost = matches!(result, Ok(Command::Lose));
        let mut next = run.clone();
        let result = result.and_then(|command| next.apply(command));
        // The write of a tool and the run change together, and only for the holder of the claim.
        let result = match result {
            Ok(()) => {
                let transaction = self.db.begin().await?;
                let saved = Runs::of(&transaction, &caller.access)
                    .complete(id, &claim, seal, &next)
                    .await?;
                let written = match (saved, write) {
                    (Some(_), Some(write)) => {
                        write.save(&Store::new(&transaction, &caller.access)).await
                    }
                    _ => Ok(()),
                };
                match written {
                    Ok(()) => {
                        transaction.commit().await?;
                        Ok(saved)
                    }
                    Err(error) => {
                        transaction.rollback().await?;
                        Err(error)
                    }
                }
            }
            Err(error) => Err(error),
        };
        trace::event(
            trace,
            "effect.completed",
            kind,
            if result.is_ok() && !lost {
                TraceResult::Success
            } else {
                TraceResult::Failure
            },
            started,
        );
        let saved = match result {
            Ok(saved) => saved,
            Err(error) => {
                next = run;
                next.apply(Command::Fail { error }).map_err(conflict)?;
                runs.complete(id, &claim, seal, &next).await?
            }
        };
        let version = saved.ok_or_else(|| conflict("Run was deleted or the step was given up"))?;
        Ok(run_response(StatusCode::OK, version, next))
    }
}
