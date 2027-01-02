mod effects;
mod trace;

use intelligence_core::space::{AccessError, Directory, revision, valid_id};
use intelligence_core::{
    Command, Effect, Run,
    routing::Catalog,
    trace::{HEADER, TraceId, TraceResult, operation},
};
use serde::Deserialize;
use serde_json::json;

use intelligence_database::d1::{Change, Store};
use worker::{Context, Env, Method, Request, Response, Result, event};

const MAX_BODY_BYTES: usize = 32 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRun {
    route: Option<String>,
    goal: String,
}

#[derive(Deserialize)]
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

    let tokens: Directory = serde_json::from_str(&env.secret("TENANT_TOKENS")?.to_string())?;
    let authorization = request.headers().get("Authorization")?.unwrap_or_default();
    let expected = request.headers().get("X-Intelligence-Space")?;
    let space = match tokens.authorize(&authorization, expected.as_deref().map(str::as_bytes)) {
        Ok(space) => space,
        Err(AccessError::Unauthorized) => return error_response(401, "Unauthorized"),
        Err(AccessError::Mismatch) => return error_response(403, "Workspace owner mismatch"),
    };
    let tenant = space.id();
    if path == "/timer-auth" && request.method() == Method::Get {
        return Response::from_json(&json!({ "tenant": tenant }));
    }
    if path == "/index-repair"
        && request.method() == Method::Post
        && worker::js_sys::Reflect::get(env, &"INDEX_JOB".into())?.as_bool() == Some(true)
    {
        let db = Store::connect(env.d1("STATE")?, space)
            .await
            .map_err(storage_error)?;
        effects::repair(env, &db, trace).await?;
        return Response::empty();
    }
    let mut segments = path.split('/');
    let (Some(""), Some("runs"), Some(id)) = (segments.next(), segments.next(), segments.next())
    else {
        return error_response(404, "Route not found");
    };
    let action = segments.next();
    if !valid_id(id) || segments.next().is_some() {
        return error_response(404, "Route not found");
    }
    let db = Store::connect(env.d1("STATE")?, space)
        .await
        .map_err(storage_error)?;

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
            if request
                .headers()
                .get("Content-Length")?
                .and_then(|s| s.parse::<usize>().ok())
                .is_none_or(|n| n > 100000)
            {
                return error_response(413, "Message too large");
            }
            let Some(saved) = load_run(&db, id).await? else {
                return error_response(404, "Run not found");
            };
            let run: Run = serde_json::from_str(&saved.state)?;
            if !run.accepts_message() {
                return error_response(409, "Run closed");
            }
            let Ok(msg) = request.json::<intelligence_core::Incoming>().await else {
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
        (Method::Post, None) => create_run(&mut request, env, &db, tenant, id).await,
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
            let Some(header) = request.headers().get("If-Match")? else {
                return error_response(428, "If-Match is required");
            };
            let Some(version) = revision::<u32>(&header) else {
                return error_response(400, "Expected a quoted run version in If-Match");
            };
            let Some(saved) = load_run(&db, id).await? else {
                return error_response(404, "Run not found");
            };
            if saved.revision != version {
                return error_response(412, "Run version changed");
            }

            match action {
                "step" => step(env, &db, tenant, id, saved, trace).await,
                "compact" => update(&db, id, saved, Command::Compact).await,
                "approve" => {
                    let mut run: Run = serde_json::from_str(&saved.state)?;
                    if !catalog(env)?.check(tenant, &mut run) {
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
                    if request
                        .headers()
                        .get("Content-Length")?
                        .and_then(|v| v.parse::<usize>().ok())
                        .is_none_or(|n| n > 16384)
                    {
                        return error_response(413, "Expected a bounded receipt");
                    }
                    let output = request.text().await?;
                    if action == "steer" {
                        let mut run: Run = serde_json::from_str(&saved.state)?;
                        if !catalog(env)?.check(tenant, &mut run) {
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
    request: &mut Request,
    env: &Env,
    db: &Store,
    tenant: &str,
    id: &str,
) -> Result<Response> {
    let Some(length) = request
        .headers()
        .get("Content-Length")?
        .and_then(|length| length.parse::<usize>().ok())
    else {
        return error_response(411, "Content-Length is required");
    };
    if length > MAX_BODY_BYTES {
        return error_response(413, "Run request is too large");
    }

    let bytes = request.bytes().await?;
    if bytes.len() > MAX_BODY_BYTES {
        return error_response(413, "Run request is too large");
    }
    let Ok(input) = serde_json::from_slice::<CreateRun>(&bytes) else {
        return error_response(400, "Expected a JSON object with a goal string");
    };
    let mut run = match Run::new(input.goal) {
        Ok(run) => run,
        Err(error) => return error_response(400, &error),
    };

    let Some(selected) = catalog(env)?.select(tenant, input.route.as_deref()) else {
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
    tenant: &str,
    id: &str,
    saved: SavedRun,
    trace: &TraceId,
) -> Result<Response> {
    let mut run: Run = serde_json::from_str(&saved.state)?;
    if !catalog(env)?.check(tenant, &mut run) {
        return error_response(403, "Model route changed or denied");
    }
    if !worker::js_sys::Reflect::get(env, &"RUN_STREAM".into())?.is_undefined() && !run.can_stream()
    {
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
