mod effects;
mod trace;

use futures_util::TryStreamExt;
use harness_protocol::{Call, CreateRun, MAX_BODY_BYTES, SPACE_HEADER, valid_id};
use intelligence_core::{
    Command, Effect, Run,
    routing::{Caller, Catalog},
    space::revision,
    trace::{HEADER, TraceId, TraceResult, operation},
};
use serde_json::json;

use intelligence_database::{
    access::{Access, Denied, Registry},
    d1::{Change, Store, connect},
    orm::DatabaseConnection,
};
use worker::{Context, Env, Method, Request, Response, Result, event, wasm_bindgen::JsValue};

const MAX_RUN_BYTES: usize = 32 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;

struct SavedRun {
    state: String,
    revision: u32,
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
    let db = Store::new(db, &access);

    match (request.method(), action) {
        (Method::Get, Some("pending")) => {
            let Some(saved) = load_run(&db, id).await? else {
                return error_response(404, "Run not found");
            };
            let run: Run = serde_json::from_str(&saved.state)?;
            let queued = db
                .inbox()
                .next(id, run.inbox_cursor)
                .await
                .map_err(storage_error)?
                .is_some();
            Response::from_json(&json!({"queued":queued && run.accepts_message()}))
        }
        (Method::Post, Some("enqueue")) => {
            let Some(saved) = load_run(&db, id).await? else {
                return error_response(404, "Run not found");
            };
            let run: Run = serde_json::from_str(&saved.state)?;
            if !run.accepts_message() {
                return error_response(409, "Run closed");
            }
            let Ok(msg) = serde_json::from_slice::<intelligence_core::Incoming>(&body) else {
                return error_response(400, "Invalid message");
            };
            let Some(position) = db
                .inbox()
                .enqueue(id, &msg.message_id, &msg.content)
                .await
                .map_err(storage_error)?
            else {
                return error_response(409, "Invalid, conflicting or full inbox");
            };
            Ok(Response::from_json(&json!({"position":position}))?.with_status(202))
        }
        (Method::Post, Some("drive")) => {
            let Some(saved) = load_run(&db, id).await? else {
                return error_response(404, "Run not found");
            };
            if !catalog(env)?.check(caller, &mut serde_json::from_str(&saved.state)?) {
                return error_response(403, "Model route changed or denied");
            }
            grant_response(&access)
        }
        (Method::Post, None) => create_run(&body, env, &db, caller, id).await,
        (Method::Get, None) => match load_run(&db, id).await? {
            Some(saved) => run_response(&serde_json::from_str(&saved.state)?, saved.revision, 200),
            None => error_response(404, "Run not found"),
        },
        (
            Method::Post,
            Some(
                action @ ("step" | "approve" | "cancel" | "retry" | "compact" | "reject" | "steer"
                | "receipt"),
            ),
        ) => {
            let Some(version) = version else {
                return error_response(428, "If-Match is required");
            };
            let Some(saved) = load_run(&db, id).await? else {
                return error_response(404, "Run not found");
            };
            if saved.revision != version {
                return error_response(412, "Run version changed");
            }

            match action {
                "step" => step(env, &db, caller, id, saved, trace).await,
                "compact" => update(&db, id, saved, Command::Compact).await,
                "approve" => {
                    let mut run: Run = serde_json::from_str(&saved.state)?;
                    if !catalog(env)?.check(caller, &mut run) {
                        return error_response(403, "Model route changed or denied");
                    }
                    let saved = SavedRun {
                        state: serde_json::to_string(&run)?,
                        ..saved
                    };
                    update(&db, id, saved, Command::Approve).await
                }
                "reject" => update(&db, id, saved, Command::Reject).await,
                "receipt" | "steer" => {
                    if body.len() > MAX_TEXT_BYTES {
                        return error_response(413, "Expected a bounded receipt");
                    }
                    let Ok(output) = String::from_utf8(body) else {
                        return error_response(400, "Expected UTF-8 text");
                    };
                    if action == "steer" {
                        let mut run: Run = serde_json::from_str(&saved.state)?;
                        if !catalog(env)?.check(caller, &mut run) {
                            return error_response(403, "Model route changed or denied");
                        }
                        update(
                            &db,
                            id,
                            saved,
                            Command::Steer {
                                instruction: output,
                            },
                        )
                        .await
                    } else {
                        update(&db, id, saved, Command::Receipt { output }).await
                    }
                }
                "cancel" => update(&db, id, saved, Command::Cancel).await,
                "retry" => update(&db, id, saved, Command::Retry).await,
                _ => unreachable!(),
            }
        }
        _ => error_response(404, "Route not found"),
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
    db: &Store,
    caller: Caller<'_>,
    id: &str,
) -> Result<Response> {
    if body.len() > MAX_RUN_BYTES {
        return error_response(413, "Run request is too large");
    }
    let Ok(input) = serde_json::from_slice::<CreateRun>(body) else {
        return error_response(400, "Expected a JSON object with a goal string");
    };
    let mut run = match Run::new(input.goal) {
        Ok(run) => run,
        Err(error) => return error_response(400, &error),
    };

    let Some(selected) = catalog(env)?.select(caller, input.route.as_deref()) else {
        return error_response(403, "Model route denied");
    };
    run.route = Some(selected);
    if !db
        .create(id, &serde_json::to_string(&run)?)
        .await
        .map_err(storage_error)?
    {
        return error_response(409, "Run already exists");
    }
    run_response(&run, 0, 201)
}

fn storage_error(_: impl std::fmt::Display) -> worker::Error {
    worker::Error::from("State storage failed")
}
async fn load_run(db: &Store, id: &str) -> Result<Option<SavedRun>> {
    db.load(id)
        .await
        .map_err(storage_error)?
        .map(|row| {
            Ok(SavedRun {
                state: row.state,
                revision: u32::try_from(row.revision).map_err(storage_error)?,
            })
        })
        .transpose()
}
async fn update(db: &Store, id: &str, saved: SavedRun, command: Command) -> Result<Response> {
    let mut run: Run = serde_json::from_str(&saved.state)?;
    if let Err(error) = run.apply(command) {
        return error_response(409, &error);
    }
    save_run(db, id, saved.revision, &run, false).await
}

async fn step(
    env: &Env,
    db: &Store,
    caller: Caller<'_>,
    id: &str,
    saved: SavedRun,
    trace: &TraceId,
) -> Result<Response> {
    let mut run: Run = serde_json::from_str(&saved.state)?;
    if !catalog(env)?.check(caller, &mut run) {
        return error_response(403, "Model route changed or denied");
    }
    if !property(env, "RUN_STREAM")?.is_undefined() && !run.can_stream() {
        return error_response(409, "Requires text-only route");
    }
    if let Some(text) = db
        .inbox()
        .next(id, run.inbox_cursor)
        .await
        .map_err(storage_error)?
    {
        run.deliver(text);
    }
    let Some(effect) = run.effect() else {
        return error_response(409, "Run has no pending effect");
    };

    let claim = db
        .change(id, saved.revision, Change::Claim)
        .await
        .map_err(storage_error)?;
    let Some(claim) = claim else {
        return conflict();
    };

    let started = trace::now();
    let operation = match &effect {
        Effect::Model { .. } => "model",
        Effect::Tool { .. } => "tool",
    };
    let result = match effects::execute(
        env,
        db,
        effect,
        trace,
        run.target().expect("checked route"),
    )
    .await
    {
        Ok(command) => run.apply(command),
        Err(_) => Err("Run effect failed".into()),
    };
    trace::event(
        trace,
        "effect.completed",
        operation,
        if result.is_ok() {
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

    save_run(db, id, claim, &run, true).await
}
async fn save_run(
    db: &Store,
    id: &str,
    revision: u32,
    run: &Run,
    claimed: bool,
) -> Result<Response> {
    let state = serde_json::to_string(run)?;
    let change = if claimed {
        Change::Complete(&state)
    } else {
        Change::Edit(&state)
    };
    let updated = db
        .change(id, revision, change)
        .await
        .map_err(storage_error)?;
    match updated {
        Some(version) => run_response(run, version, 200),
        None => conflict(),
    }
}

fn run_response(run: &Run, version: u32, status: u16) -> Result<Response> {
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
