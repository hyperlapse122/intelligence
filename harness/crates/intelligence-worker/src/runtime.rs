mod effects;
mod trace;

use futures_util::TryStreamExt;
use harness_protocol::{Call, CreateRun, MAX_BODY_BYTES, SEAL_HEADER, SPACE_HEADER, valid_id};
use intelligence_core::{
    Command, Effect, Run, Status,
    routing::{Caller, Catalog},
    space::revision,
    trace::{HEADER, TraceId, TraceResult, operation},
};
use serde_json::json;

use intelligence_database::{
    access::{Access, Denied, Registry},
    d1::{Store, connect},
    orm::DatabaseConnection,
    runs::{Claim, Created, Removed, Saved, Unreadable, expire},
    seal::Seal,
};
use worker::{Context, Env, Method, Request, Response, Result, event, wasm_bindgen::JsValue};

const MAX_RUN_BYTES: usize = 32 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;

/// The runs of one caller, with the key of the run unless it is a background run.
struct Runs<'a> {
    db: &'a Store,
    seal: Option<Seal>,
    id: &'a str,
}

#[event(fetch)]
pub async fn fetch(request: Request, env: Env, _context: Context) -> Result<Response> {
    let id = trace::request_id(&request)?;
    let operation = operation(request.method().as_ref(), &request.path());
    let start = trace::now();
    let mut response = match route(request, &env, &id).await {
        Ok(response) => response,
        Err(_) => error_response(500, "Worker request failed")?,
    };
    response.headers_mut().set("Cache-Control", "no-store")?;
    response.headers_mut().set(HEADER, id.as_str())?;
    trace::event(
        &id,
        "http.request",
        operation,
        TraceResult::Http(response.status_code()),
        start,
    );
    Ok(response)
}

async fn route(mut request: Request, env: &Env, trace: &TraceId) -> Result<Response> {
    let path = request.path();
    if path == "/health" && request.method() == Method::Get {
        return Response::from_json(&json!({ "status": "ok" }));
    }

    let db = connect(env.d1("STATE")?).await.map_err(storage_error)?;
    if path == "/index-repair" && property(env, "INDEX_JOB")?.as_bool() == Some(true) {
        return effects::repair_all(env, &db, trace).await;
    }
    if path == "/expire" && property(env, "EXPIRE_JOB")?.as_bool() == Some(true) {
        expire(&db).await.map_err(storage_error)?;
        return Response::empty();
    }
    let body = match read_body(&mut request).await? {
        Ok(body) => body,
        Err((status, error)) => return error_response(status, error),
    };
    let version = match request.headers().get("If-Match")? {
        None => None,
        Some(header) => match revision::<u32>(&header) {
            Some(version) => Some(version),
            None => return error_response(400, "Expected a quoted run version in If-Match"),
        },
    };
    let access = match admit(&request, env, &db, &body, version).await {
        Ok(access) => access,
        Err(Denied::Unauthorized) => return error_response(401, "Unauthorized"),
        Err(Denied::Mismatch) => return error_response(403, "Workspace owner mismatch"),
        Err(Denied::Storage(error)) => return Err(storage_error(error)),
    };
    let caller = access.caller();
    let mut segments = path.split('/');
    let (Some(""), Some(kind), Some(id)) = (segments.next(), segments.next(), segments.next())
    else {
        return error_response(404, "Route not found");
    };
    let action = segments.next();
    if (kind, action) == ("conversations", Some("timers")) {
        // `entry.js` stores these paths only. Without this check the others would look saved.
        let operation = segments.next().unwrap_or_default();
        if !valid_id(id) || !valid_id(operation) || segments.next().is_some() {
            return error_response(404, "Route not found");
        }
        // The wakeups of a timer start runs on the default route.
        if request.method() == Method::Put && catalog(env)?.select(caller, None).is_none() {
            return error_response(403, "Model route denied");
        }
        return grant_response(&access);
    }
    if kind != "runs" {
        return error_response(404, "Route not found");
    }
    if !valid_id(id) || segments.next().is_some() {
        return error_response(404, "Route not found");
    }
    let seal = match request.headers().get(SEAL_HEADER)? {
        None => None,
        Some(header) => match Seal::parse(&header) {
            Some(seal) => Some(seal),
            None => return error_response(400, "Invalid run key"),
        },
    };
    let store = Store::new(db, &access);
    let runs = Runs {
        db: &store,
        seal,
        id,
    };
    if (request.method(), action) == (Method::Post, None) {
        return create_run(&body, env, &runs, caller).await;
    }
    let loaded = runs.load().await;
    // A run that is over may still wait for the end of its deletion.
    if request.method() == Method::Delete && action.is_none() && loaded.is_ok() {
        return delete_run(&runs, &access, version).await;
    }
    let Saved {
        version: saved,
        mut run,
    } = match loaded {
        Ok(Some(saved)) => saved,
        Ok(None) => return error_response(404, "Run not found"),
        Err(Unreadable::Key) => return error_response(403, "Wrong run key"),
        Err(Unreadable::Storage(error)) => return Err(storage_error(error)),
    };
    match (request.method(), action) {
        (Method::Get, None) => return run_response(&run, saved, 200),
        (Method::Get, Some("pending")) => {
            let queued = runs.next_message(&run).await?.is_some();
            return Response::from_json(&json!({"queued":queued && run.accepts_message()}));
        }
        (Method::Post, Some("enqueue")) => {
            if !run.accepts_message() {
                return error_response(409, "Run closed");
            }
            let Ok(msg) = serde_json::from_slice::<intelligence_core::Incoming>(&body) else {
                return error_response(400, "Invalid message");
            };
            let Some(position) = store
                .runs()
                .inbox()
                .enqueue(id, &msg.message_id, &msg.content, runs.seal.as_ref())
                .await
                .map_err(storage_error)?
            else {
                return error_response(
                    409,
                    "Run is over, or the message is invalid, conflicting or too much",
                );
            };
            return Ok(Response::from_json(&json!({"position":position}))?.with_status(202));
        }
        (Method::Post, Some("drive")) => {
            if runs.seal.is_some() {
                return error_response(409, "Only background runs continue without the app");
            }
            if !catalog(env)?.check(caller, &mut run) {
                return error_response(403, "Model route changed or denied");
            }
            return grant_response(&access);
        }
        (Method::Post, Some(_)) => {}
        _ => return error_response(404, "Route not found"),
    }

    let Some(version) = version.map(i64::from) else {
        return error_response(428, "If-Match is required");
    };
    if matches!(run.status, Status::Running) {
        return conflict();
    }
    if version != saved {
        return error_response(412, "Run version changed");
    }
    if matches!(action, Some("step" | "approve" | "steer"))
        && !catalog(env)?.check(caller, &mut run)
    {
        return error_response(403, "Model route changed or denied");
    }
    let command = match action.unwrap_or_default() {
        "step" => return step(env, &runs, saved, run, trace).await,
        "compact" => Command::Compact,
        "approve" => Command::Approve,
        "reject" => Command::Reject,
        "cancel" => Command::Cancel,
        "retry" => Command::Retry,
        action @ ("receipt" | "steer") => {
            if body.len() > MAX_TEXT_BYTES {
                return error_response(413, "Expected a bounded receipt");
            }
            let Ok(text) = String::from_utf8(body) else {
                return error_response(400, "Expected UTF-8 text");
            };
            if action == "steer" {
                Command::Steer { instruction: text }
            } else {
                Command::Receipt { output: text }
            }
        }
        _ => return error_response(404, "Route not found"),
    };
    if let Err(error) = run.apply(command) {
        return error_response(409, &error);
    }
    let edited = store
        .runs()
        .edit(id, saved, runs.seal.as_ref(), &run)
        .await
        .map_err(storage_error)?;
    match edited {
        Some(version) => run_response(&run, version, 200),
        None => conflict(),
    }
}

impl Runs<'_> {
    async fn load(&self) -> std::result::Result<Option<Saved>, Unreadable> {
        self.db.runs().load(self.id, self.seal.as_ref()).await
    }
    async fn next_message(&self, run: &Run) -> Result<Option<String>> {
        self.db
            .runs()
            .inbox()
            .next(self.id, run.inbox_cursor, self.seal.as_ref())
            .await
            .map_err(storage_error)
    }
    async fn claim(&self, version: i64, run: &Run) -> Result<Option<Claim>> {
        self.db
            .runs()
            .claim(self.id, version, self.seal.as_ref(), run)
            .await
            .map_err(storage_error)
    }
    async fn complete(&self, claim: &Claim, run: &Run) -> Result<Option<i64>> {
        self.db
            .runs()
            .complete(self.id, claim, self.seal.as_ref(), run)
            .await
            .map_err(storage_error)
    }
}

/// What `entry.js` adds to the bindings of one call. No request can set it.
fn property(env: &Env, name: &str) -> Result<JsValue> {
    Ok(worker::js_sys::Reflect::get(env, &name.into())?)
}

/// Accepts a signed request, or continues work that `entry.js` saved with [`grant_response`].
async fn admit(
    request: &Request,
    env: &Env,
    db: &DatabaseConnection,
    body: &[u8],
    version: Option<u32>,
) -> std::result::Result<Access, Denied> {
    let unusable = |_| Denied::Unauthorized;
    let environment = env
        .var("INTELLIGENCE_ENVIRONMENT")
        .map_err(unusable)?
        .to_string();
    if environment.is_empty() {
        return Err(Denied::Unauthorized);
    }
    let registry = Registry {
        db,
        environment: &environment,
    };
    if let Some(grant) = property(env, "GRANT").map_err(unusable)?.as_string() {
        let grant = serde_json::from_str(&grant).map_err(|_| Denied::Unauthorized)?;
        return registry.resume(grant).await;
    }
    let url = request.url().map_err(unusable)?;
    let path = &url[worker::url::Position::BeforePath..worker::url::Position::AfterQuery];
    let header = |name| request.headers().get(name).map_err(unusable);
    registry
        .admit(
            &header("Authorization")?.unwrap_or_default(),
            header(SPACE_HEADER)?.as_deref().map(str::as_bytes),
            &Call {
                method: request.method().as_ref(),
                path,
                version: version.map(u64::from),
                body,
            },
            worker::Date::now().as_millis() / 1000,
        )
        .await
}

/// The whole body, because the token covers it. Stops reading at the limit.
async fn read_body(
    request: &mut Request,
) -> Result<std::result::Result<Vec<u8>, (u16, &'static str)>> {
    if request.inner().body().is_none() {
        return Ok(Ok(Vec::new()));
    }
    let mut stream = request.stream()?;
    let mut body = Vec::new();
    while let Some(chunk) = stream.try_next().await? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Ok(Err((413, "Request is too large")));
        }
        body.extend(chunk);
    }
    Ok(Ok(body))
}

/// Lets `entry.js` continue this work later under the same key.
fn grant_response(access: &Access) -> Result<Response> {
    let grant = serde_json::to_string(access.grant())?;
    Response::from_json(&json!({ "space": access.space(), "grant": grant }))
}

fn catalog(env: &Env) -> Result<Catalog> {
    Catalog::load(
        env.var("MODEL_ROUTES")
            .ok()
            .map(|v| v.to_string())
            .as_deref(),
        env.var("OPENAI_MODEL")?.to_string(),
        env.var("OPENAI_FALLBACK_MODEL").ok().map(|v| v.to_string()),
    )
    .map_err(worker::Error::from)
}

async fn create_run(
    body: &[u8],
    env: &Env,
    runs: &Runs<'_>,
    caller: Caller<'_>,
) -> Result<Response> {
    if body.len() > MAX_RUN_BYTES {
        return error_response(413, "Run request is too large");
    }
    let Ok(input) = serde_json::from_slice::<CreateRun>(body) else {
        return error_response(400, "Expected a JSON object with a goal string");
    };
    if runs.seal.is_some() == input.background {
        return error_response(400, "Send a run key, or ask for a background run");
    }
    let mut run = match Run::new(input.goal) {
        Ok(run) => run,
        Err(error) => return error_response(400, &error),
    };

    let Some(selected) = catalog(env)?.select(caller, input.route.as_deref()) else {
        return error_response(403, "Model route denied");
    };
    run.route = Some(selected);
    let session = property(env, "TIMER_SESSION")?.as_string();
    let created = runs
        .db
        .runs()
        .create(runs.id, runs.seal.as_ref(), &run, session.as_deref())
        .await
        .map_err(storage_error)?;
    match created {
        Created::New => run_response(&run, 0, 201),
        Created::Exists => error_response(409, "Run already exists"),
        Created::Deleted => error_response(410, "Run was deleted"),
    }
}

async fn delete_run(runs: &Runs<'_>, access: &Access, version: Option<u32>) -> Result<Response> {
    let Some(version) = version else {
        return error_response(428, "If-Match is required");
    };
    let removed = runs.db.runs().delete(runs.id, version.into()).await;
    match removed.map_err(storage_error)? {
        Removed::Run => Ok(Response::empty()?.with_status(204)),
        // `entry.js` clears the turn before it answers.
        Removed::Turn { session } => {
            Response::from_json(&json!({ "space": access.space(), "session": session }))
        }
        Removed::Changed => error_response(412, "Run version changed"),
        Removed::Missing => error_response(404, "Run not found"),
    }
}

fn storage_error(_: impl std::fmt::Display) -> worker::Error {
    worker::Error::from("State storage failed")
}

async fn step(
    env: &Env,
    runs: &Runs<'_>,
    version: i64,
    mut run: Run,
    trace: &TraceId,
) -> Result<Response> {
    if !property(env, "RUN_STREAM")?.is_undefined() && !run.can_stream() {
        return error_response(409, "Requires text-only route");
    }
    if let Some(text) = runs.next_message(&run).await? {
        run.deliver(text);
    }
    let Some(effect) = run.effect() else {
        return error_response(409, "Run has no pending effect");
    };
    let Some(claim) = runs.claim(version, &run).await? else {
        return conflict();
    };

    let started = trace::now();
    let operation = match &effect {
        Effect::Model { .. } => "model",
        Effect::Tool { .. } => "tool",
    };
    let target = run.target().expect("checked route");
    let result = match effects::execute(env, runs.db, effect, trace, target).await {
        Ok(command) => {
            let lost = matches!(command, Command::Lose);
            run.apply(command).map(|()| lost)
        }
        Err(_) => Err("Run effect failed".into()),
    };
    trace::event(
        trace,
        "effect.completed",
        operation,
        if matches!(result, Ok(false)) {
            TraceResult::Success
        } else {
            TraceResult::Failure
        },
        started,
    );
    if let Err(error) = result {
        run.apply(Command::Fail { error })
            .map_err(worker::Error::from)?;
    }
    match runs.complete(&claim, &run).await? {
        Some(version) => run_response(&run, version, 200),
        None => error_response(409, "Run was deleted or the step was given up"),
    }
}

fn run_response(run: &Run, version: i64, status: u16) -> Result<Response> {
    let mut response =
        Response::from_json(&json!({ "version": version, "run": run }))?.with_status(status);
    response
        .headers_mut()
        .set("ETag", &format!("\"{version}\""))?;
    Ok(response)
}

fn conflict() -> Result<Response> {
    error_response(409, "Run changed or a step is in progress")
}

fn error_response(status: u16, error: &str) -> Result<Response> {
    Ok(Response::from_json(&json!({ "error": error }))?.with_status(status))
}
