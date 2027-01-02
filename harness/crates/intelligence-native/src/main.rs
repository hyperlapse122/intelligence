mod artifacts;
mod tools;
mod trace;

use std::{
    env,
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
use harness_protocol::{Action, Call, CreateRun, MAX_BODY_BYTES, SPACE_HEADER, valid_id};
use intelligence_core::{
    Command, Effect, Run,
    trace::{TraceId, TraceResult},
};
use intelligence_core::{routing::Catalog, space::revision};
use intelligence_database::{
    access::{Access, Denied, Registry},
    orm::{DatabaseConnection, DatabaseTransaction, DbErr, RuntimeErr, TransactionTrait},
    service_store::Store,
};
use reqwest::{Client, Url};
use serde::Serialize;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
type ToolStore<'a> = Store<'a, DatabaseTransaction>;

#[derive(Clone)]
struct App {
    db: DatabaseConnection,
    http: Client,
    environment: String,
    provider: Url,
    provider_key: Option<String>,
    gateway: bool,
    catalog: Catalog,
    embedding_model: String,
    search: Option<Url>,
    browse_hosts: Vec<String>,
    artifacts: artifacts::Artifacts,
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
    fn from(error: DbErr) -> Self {
        if let DbErr::Exec(RuntimeErr::SqlxError(sqlx::Error::Database(error)))
        | DbErr::Query(RuntimeErr::SqlxError(sqlx::Error::Database(error))) = &error
        {
            if error.code().as_deref() == Some("55P03") {
                return Self(StatusCode::CONFLICT, "Run is busy".into());
            }
            if error.is_unique_violation() {
                return Self(StatusCode::CONFLICT, "Run already exists".into());
            }
        }
        Self(
            StatusCode::SERVICE_UNAVAILABLE,
            "Storage unavailable".into(),
        )
    }
}

fn required(name: &str) -> Result<String, String> {
    env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} is required"))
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
    parts.extensions.insert(access);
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let environment = required("INTELLIGENCE_ENVIRONMENT")?;
    let provider = endpoint(&format!(
        "{}/",
        required("OPENAI_BASE_URL")?.trim_end_matches('/')
    ))?;
    if provider.query().is_some() {
        return Err("OPENAI_BASE_URL must omit query parameters".into());
    }
    let gateway = provider.host_str() == Some("gateway.ai.cloudflare.com");
    if gateway {
        let parts: Vec<_> = provider.path().trim_matches('/').split('/').collect();
        if provider.scheme() != "https"
            || provider.port().is_some()
            || parts.len() != 4
            || parts[0] != "v1"
            || parts[1].len() != 32
            || !parts[1].bytes().all(|b| b.is_ascii_hexdigit())
            || parts[2] != "intelligence"
            || parts[3] != "openai"
        {
            return Err("Expected the authenticated intelligence OpenAI gateway URL".into());
        }
    }
    let provider_key = if gateway {
        Some(required("AI_GATEWAY_TOKEN")?)
    } else {
        env::var("OPENAI_API_KEY")
            .ok()
            .filter(|key| !key.is_empty())
    };
    let model = required("OPENAI_MODEL")?;
    let embedding_model = required("OPENAI_EMBEDDING_MODEL")?;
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

    let app = App {
        artifacts,
        db: intelligence_database::postgres_connection(&db),
        http,
        environment,
        provider,
        provider_key,
        gateway,
        catalog: Catalog::load(
            env::var("MODEL_ROUTES").ok().as_deref(),
            model,
            env::var("OPENAI_FALLBACK_MODEL").ok(),
        )?,
        embedding_model,
        search,
        browse_hosts,
    };
    let router = Router::new()
        .route("/runs/{id}", post(create).get(read))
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
    Extension(access): Extension<Access>,
    Json(input): Json<CreateRun>,
) -> Result<Response, ApiError> {
    validate_run_id(&id)?;
    let mut run = Run::new(input.goal).map_err(|error| ApiError(StatusCode::BAD_REQUEST, error))?;
    run.route = Some(
        app.catalog
            .select(access.caller(), input.route.as_deref())
            .ok_or_else(|| ApiError(StatusCode::FORBIDDEN, "Model route denied".into()))?,
    );
    Store::new(&app.db, &access)
        .create(&id, serde_json::to_value(&run).map_err(invalid_state)?)
        .await?;
    Ok(run_response(StatusCode::CREATED, 0, run))
}

async fn read(
    State(app): State<App>,
    Path(id): Path<String>,
    Extension(access): Extension<Access>,
) -> Result<Response, ApiError> {
    validate_run_id(&id)?;
    let row = Store::new(&app.db, &access)
        .read(&id)
        .await?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Run not found".into()))?;
    Ok(run_response(
        StatusCode::OK,
        row.version,
        serde_json::from_value(row.state).map_err(invalid_state)?,
    ))
}
fn invalid_state(_: serde_json::Error) -> ApiError {
    ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "Storage unavailable".into(),
    )
}

struct Advance {
    id: String,
    action: Action,
    access: Access,
    trace: TraceId,
    headers: HeaderMap,
    body: axum::body::Bytes,
}

async fn advance(
    State(app): State<App>,
    Path((id, action)): Path<(String, Action)>,
    Extension(access): Extension<Access>,
    Extension(trace): Extension<TraceId>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    validate_run_id(&id)?;
    let streams = action == Action::Step
        && headers
            .get(header::ACCEPT)
            .is_some_and(|v| v == "application/x-ndjson");
    let request = Advance {
        id,
        action,
        access,
        trace,
        headers,
        body,
    };
    if !streams {
        return app.advance(request, None).await;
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

impl App {
    async fn advance(
        &self,
        request: Advance,
        sink: Option<&tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Response, ApiError> {
        let Advance {
            id,
            action,
            access,
            trace,
            headers,
            body,
        } = request;
        if matches!(action, Action::Enqueue) {
            let store = Store::new(&self.db, &access);
            let row = store
                .read(&id)
                .await?
                .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Run not found".into()))?;
            let run: Run = serde_json::from_value(row.state).map_err(invalid_state)?;
            if !run.accepts_message() {
                return Err(ApiError(StatusCode::CONFLICT, "Run closed".into()));
            }
            let msg: intelligence_core::Incoming = serde_json::from_slice(&body)
                .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "Invalid message".into()))?;
            let position = store
                .inbox()
                .enqueue(&id, &msg.message_id, &msg.content)
                .await?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::CONFLICT,
                        "Invalid, conflicting or full inbox".into(),
                    )
                })?;
            return Ok((StatusCode::ACCEPTED, Json(json!({"position":position}))).into_response());
        }
        let expected = expected_version(&headers)?;
        let transaction = self.db.begin().await?;
        let row = Store::new(&transaction, &access)
            .lock_run(&id)
            .await?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Run not found".into()))?;
        let version = row.version;
        if expected != version {
            return Err(ApiError(
                StatusCode::PRECONDITION_FAILED,
                "Run version changed".into(),
            ));
        }
        let mut run: Run = serde_json::from_value(row.state).map_err(invalid_state)?;
        if matches!(action, Action::Approve | Action::Step | Action::Steer)
            && !self.catalog.check(access.caller(), &mut run)
        {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                "Model route changed or denied".into(),
            ));
        }
        if sink.is_some() && !run.can_stream() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Requires text-only route".into(),
            ));
        }
        let command = match action {
            Action::Enqueue => unreachable!(),
            Action::Steer => Command::Steer {
                instruction: String::from_utf8(body.to_vec())
                    .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "Invalid instruction".into()))?,
            },
            Action::Compact => Command::Compact,
            Action::Approve => Command::Approve,
            Action::Reject => Command::Reject,
            Action::Receipt => Command::Receipt {
                output: String::from_utf8(body.to_vec()).map_err(|_| {
                    ApiError(StatusCode::BAD_REQUEST, "Expected a UTF-8 receipt".into())
                })?,
            },
            Action::Cancel => Command::Cancel,
            Action::Retry => Command::Retry,
            Action::Step => {
                if let Some(text) = Store::new(&transaction, &access)
                    .inbox()
                    .next(&id, run.inbox_cursor)
                    .await?
                {
                    run.deliver(text);
                }
                let effect = run.effect().ok_or_else(|| {
                    ApiError(StatusCode::CONFLICT, "Run has no pending step".into())
                })?;
                let started = std::time::Instant::now();
                match effect {
                    Effect::Model { body } => match self
                        .complete(&trace, body, run.target().expect("checked route"), sink)
                        .await
                    {
                        Ok(response) => {
                            let mut next = run.clone();
                            match next.apply(Command::Model { response }) {
                                Ok(()) => {
                                    trace::event(
                                        &trace,
                                        "effect.completed",
                                        "model",
                                        TraceResult::Success,
                                        started,
                                    );
                                    run = next;
                                    return persist(transaction, &access, &id, version, run).await;
                                }
                                Err(error) => {
                                    trace::event(
                                        &trace,
                                        "effect.completed",
                                        "model",
                                        TraceResult::Failure,
                                        started,
                                    );
                                    Command::Fail { error }
                                }
                            }
                        }
                        Err(error) => {
                            trace::event(
                                &trace,
                                "effect.completed",
                                "model",
                                TraceResult::Failure,
                                started,
                            );
                            Command::Fail { error }
                        }
                    },
                    Effect::Tool {
                        name, arguments, ..
                    } => {
                        // A tool failure can abort its PostgreSQL transaction. Keep a
                        // savepoint so the run can still record the failure.

                        let savepoint = transaction.begin().await?;
                        match self
                            .tool(
                                &trace,
                                &Store::new(&savepoint, &access),
                                (&id, version),
                                &name,
                                arguments,
                            )
                            .await
                        {
                            Ok(output) => {
                                savepoint.commit().await?;
                                trace::event(
                                    &trace,
                                    "effect.completed",
                                    "tool",
                                    TraceResult::Success,
                                    started,
                                );
                                Command::Tool { output }
                            }
                            Err(error) => {
                                savepoint.rollback().await?;
                                trace::event(
                                    &trace,
                                    "effect.completed",
                                    "tool",
                                    TraceResult::Failure,
                                    started,
                                );
                                Command::Fail { error }
                            }
                        }
                    }
                }
            }
        };
        run.apply(command)
            .map_err(|error| ApiError(StatusCode::CONFLICT, error))?;
        persist(transaction, &access, &id, version, run).await
    }
}

async fn persist(
    transaction: DatabaseTransaction,
    access: &Access,
    id: &str,
    version: i64,
    run: Run,
) -> Result<Response, ApiError> {
    let next = Store::new(&transaction, access)
        .save(
            id,
            version,
            serde_json::to_value(&run).map_err(invalid_state)?,
        )
        .await?
        .ok_or_else(|| ApiError(StatusCode::CONFLICT, "Run version changed".into()))?;
    transaction.commit().await?;
    Ok(run_response(StatusCode::OK, next, run))
}
