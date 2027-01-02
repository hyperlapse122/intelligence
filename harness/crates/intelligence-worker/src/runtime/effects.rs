use intelligence_core::space::valid_id;
use intelligence_core::{
    Command, Effect,
    provider::{EMBEDDINGS, Provider, embedding},
    stream::Completion,
    trace::{HEADER, TraceId, TraceResult},
};

use super::trace;
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use worker::d1::serde_wasm_bindgen;
use worker::js_sys::{Float32Array, Function, Promise, Reflect};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::wasm_bindgen_futures::JsFuture;
use worker::{
    Env, Error, Fetch, Headers, Method, Request, RequestInit, RequestRedirect, Result, Url,
};

const MAX_TOOL_TEXT: usize = 16 * 1024;
const MAX_INDEX_TEXT: usize = 2 * 1024;
/// What the Vectorize index was created with.
const DIMENSIONS: u32 = 768;
const MAX_REPAIRED_SPACES: u64 = 100;

pub async fn execute(
    env: &Env,
    db: &intelligence_database::d1::Store,
    effect: Effect,
    trace: &TraceId,
    target: &intelligence_core::routing::Target,
) -> Result<Command> {
    match effect {
        Effect::Model { mut body } => {
            target.prepare(&mut body).map_err(Error::from)?;
            let sink = Reflect::get(env, &JsValue::from_str("RUN_STREAM"))?;
            if !sink.is_undefined() {
                body["stream"] = json!(true);
            }
            let provider = target.provider;
            let mut model = target.model.as_str();
            // Fetch does not tell whether a request without an answer arrived, so it may have.
            let Some(mut response) = complete(env, trace, "model.primary", provider, &body).await?
            else {
                return Ok(Command::Lose);
            };
            if let Some(fallback) = target.fallback_for(response.status_code()) {
                model = fallback;
                body["model"] = json!(fallback);
                let Some(answer) = complete(env, trace, "model.fallback", provider, &body).await?
                else {
                    return Ok(Command::Lose);
                };
                response = answer;
            }
            let status = response.status_code();
            if !(200..300).contains(&status) {
                if Provider::uncertain(status) {
                    return Ok(Command::Lose);
                }
                let error = read_error(&mut response).await;
                return Ok(Command::Fail {
                    error: provider.failure(status, &error),
                });
            }
            if !sink.is_undefined() {
                let mut chunks = response.stream()?;
                let mut decoder = Completion::new(provider);
                while let Some(chunk) = chunks.next().await {
                    let Ok(chunk) = chunk else {
                        return Ok(Command::Lose);
                    };
                    let delta = decoder.push(&chunk).map_err(Error::from)?;
                    if !delta.is_empty() {
                        call(&sink, "emit", &[JsValue::from_str(&delta)]).await?;
                    }
                }
                return Ok(decoder
                    .finish()
                    .map_or(Command::Lose, |response| Command::Model { response }));
            }
            let Ok(text) = response.text().await else {
                return Ok(Command::Lose);
            };
            let reply = serde_json::from_str(&text)?;
            Ok(match provider.decode(model, &reply) {
                Ok(response) => Command::Model { response },
                Err(error) => Command::Fail {
                    error: error.into(),
                },
            })
        }
        Effect::Tool {
            name, arguments, ..
        } => {
            let output = tool(env, db, &name, &arguments, trace).await?;
            Ok(Command::Tool { output })
        }
    }
}

async fn tool(
    env: &Env,
    db: &intelligence_database::d1::Store,
    name: &str,
    input: &Value,
    trace: &TraceId,
) -> Result<String> {
    let tenant = db.tenant();
    match name {
        "memory_put" => {
            let key = key(input)?;
            let value = text(input, "value")?;
            let Some(vector) = embed(env, value, trace).await? else {
                db.remember(key, value)
                    .await
                    .map_err(super::storage_error)?;
                return Ok("Saved memory".into());
            };
            let index = binding(env, "SEARCH")?;
            db.remember_indexed(key,value,async |vector_id| {
                let vectors=json!([{"id":format!("memory-{vector_id}"),"namespace":tenant,"values":vector}]);
                let unavailable=|_:Error|intelligence_database::orm::DbErr::Custom("Index unavailable".into());
                let payload=serialize(&vectors).map_err(unavailable)?;
                call(&index,"upsert",&[payload]).await.map_err(unavailable)?;
                Ok(())
            }).await.map_err(super::storage_error)?;
            Ok("Saved memory".into())
        }
        "memory_get" => {
            let value = db.recall(key(input)?).await.map_err(super::storage_error)?;
            Ok(value.unwrap_or_else(|| "Memory not found".into()))
        }
        "artifact_put" => {
            let path = format!("{tenant}/{}", key(input)?);
            let value = text(input, "value")?;
            env.bucket("ARTIFACTS")?
                .put(path, value.as_bytes().to_vec())
                .execute()
                .await?;
            Ok("Saved artifact".into())
        }
        "artifact_get" => {
            let path = format!("{tenant}/{}", key(input)?);
            let Some(object) = env.bucket("ARTIFACTS")?.get(path).execute().await? else {
                return Ok("Artifact not found".into());
            };
            if object.size() > MAX_TOOL_TEXT as u64 {
                return Err(Error::from("Artifact is too large"));
            }
            let body = object
                .body()
                .ok_or_else(|| Error::from("Artifact body is missing"))?;
            body.text().await
        }
        "search" | "memory_search" => search(env, db, text(input, "query")?, trace).await,
        "browse" => browse(env, text(input, "url")?).await,
        _ => Err(Error::from("Unknown run tool")),
    }
}

/// `None` when no answer arrived.
async fn complete(
    env: &Env,
    trace: &TraceId,
    operation: &'static str,
    provider: Provider,
    body: &Value,
) -> Result<Option<worker::Response>> {
    let body = provider.encode(body).map_err(Error::from)?;
    let (url, headers) = gateway(env, provider, provider.completions())?;
    Ok(post_json(trace, operation, &url, headers, &body).await.ok())
}

/// The start of a refusal, which names its kind. A longer one is cut and then has no kind.
async fn read_error(response: &mut worker::Response) -> Vec<u8> {
    let mut body = Vec::new();
    if let Ok(mut chunks) = response.stream() {
        while let Some(Ok(chunk)) = chunks.next().await {
            body.extend(chunk);
            if body.len() > MAX_TOOL_TEXT {
                break;
            }
        }
    }
    body
}

/// The gateway adds the stored key of the provider, so a request carries none.
fn gateway(env: &Env, provider: Provider, path: &str) -> Result<(String, Headers)> {
    let account = account(env)?;
    let gateway = env.var("AI_GATEWAY_ID")?.to_string();
    if account.len() != 32
        || !account.bytes().all(|b| b.is_ascii_hexdigit())
        || gateway != "intelligence"
    {
        return Err(Error::from("Invalid gateway configuration"));
    }
    let headers = Headers::new();
    headers.set(
        "cf-aig-authorization",
        &format!("Bearer {}", env.secret("AI_GATEWAY_TOKEN")?),
    )?;
    headers.set("cf-aig-byok-alias", "default")?;
    headers.set("cf-aig-skip-cache", "true")?;
    headers.set("cf-aig-collect-log", "false")?;
    let name = match provider {
        Provider::Anthropic => {
            headers.set("anthropic-version", Provider::ANTHROPIC_VERSION)?;
            "anthropic"
        }
        Provider::OpenRouter => "openrouter",
    };
    Ok((
        format!("https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/{name}/{path}"),
        headers,
    ))
}

/// Empty in a deployment that finds memory by its words.
fn embedding_model(env: &Env) -> Result<String> {
    Ok(env.var("INTELLIGENCE_EMBEDDING_MODEL")?.to_string())
}

async fn embed(env: &Env, input: &str, trace: &TraceId) -> Result<Option<Vec<f32>>> {
    let model = embedding_model(env)?;
    if model.is_empty() {
        return Ok(None);
    }
    let (url, headers) = gateway(env, Provider::OpenRouter, EMBEDDINGS)?;
    let request = embedding(&model, input, Some(DIMENSIONS));
    let mut response = post_json(trace, "embedding", &url, headers, &request).await?;
    if !(200..300).contains(&response.status_code()) {
        return Err(Error::from("Gateway embedding failed"));
    }
    let data: Value = response.json().await?;
    let vector: Vec<f32> = serde_json::from_value(data["data"][0]["embedding"].clone())?;
    if vector.len() != DIMENSIONS as usize
        || !vector.iter().all(|v| v.is_finite())
        || vector.iter().all(|v| *v == 0.)
    {
        return Err(Error::from("Invalid embedding"));
    }
    Ok(Some(vector))
}

/// One waiting row per space, with at most four embedding requests in flight.
pub(super) async fn repair_all(
    env: &Env,
    db: &intelligence_database::orm::DatabaseConnection,
    trace: &TraceId,
) -> Result<worker::Response> {
    if embedding_model(env)?.is_empty() {
        return worker::Response::empty();
    }
    let spaces = intelligence_database::d1::Store::pending(db, MAX_REPAIRED_SPACES)
        .await
        .map_err(super::storage_error)?;
    let failures = futures_util::stream::iter(&spaces)
        .map(|space| repair(env, space, trace))
        .buffer_unordered(4)
        .filter(|result| std::future::ready(result.is_err()))
        .count()
        .await;
    if failures > 0 {
        return Err(Error::from("Index repair incomplete"));
    }
    worker::Response::empty()
}

async fn repair(env: &Env, db: &intelligence_database::d1::Store, trace: &TraceId) -> Result<()> {
    // Repair at most one interrupted write per search, even after an isolate restart.
    if let Some((key, value, id)) = db.pending_index().await.map_err(super::storage_error)? {
        let Some(vector) = embed(env, &value, trace).await? else {
            return Ok(());
        };
        let index = binding(env, "SEARCH")?;
        db.index(&key,&value,&id,async |vector_id| {
            let vectors=json!([{"id":format!("memory-{vector_id}"),"namespace":db.tenant(),"values":vector}]);
            let unavailable=|_:Error|intelligence_database::orm::DbErr::Custom("Index unavailable".into());
            let payload=serialize(&vectors).map_err(unavailable)?;
            call(&index,"upsert",&[payload]).await.map_err(unavailable)?;
            Ok(())
        }).await.map_err(super::storage_error)?;
    }
    Ok(())
}

async fn search(
    env: &Env,
    db: &intelligence_database::d1::Store,
    query: &str,
    trace: &TraceId,
) -> Result<String> {
    repair(env, db, trace).await?;
    let found = match embed(env, query, trace).await? {
        Some(vector) => nearest(env, db, &vector).await?,
        None => db.matching(query).await.map_err(super::storage_error)?,
    };
    let mut results = Vec::new();
    for (id, score, key, value) in found {
        let text = &value[..value.floor_char_boundary(MAX_INDEX_TEXT)];
        results.push(json!({"id":id,"score":score,"metadata":{"key":key,"text":text}}));
        if serde_json::to_vec(&results)?.len() > MAX_TOOL_TEXT - 64 {
            results.pop();
            break;
        }
    }
    Ok(json!({"count":results.len(),"matches":results}).to_string())
}

async fn nearest(
    env: &Env,
    db: &intelligence_database::d1::Store,
    vector: &[f32],
) -> Result<Vec<(String, f64, String, String)>> {
    let index = binding(env, "SEARCH")?;
    let options = json!({ "namespace": db.tenant(), "topK": 5, "returnMetadata": "none" });
    let matches = call(
        &index,
        "query",
        &[Float32Array::from(vector).into(), serialize(&options)?],
    )
    .await?;
    let matches: Value = serde_wasm_bindgen::from_value(matches)?;
    let hits = matches["matches"]
        .as_array()
        .ok_or("Missing vector matches")?
        .iter()
        .take(5)
        .filter_map(|hit| Some((hit["id"].as_str()?.to_owned(), hit["score"].as_f64()?)))
        .collect::<Vec<_>>();
    db.ranked_memory(&hits).await.map_err(super::storage_error)
}

fn binding(env: &Env, name: &str) -> Result<JsValue> {
    let binding = Reflect::get(env, &JsValue::from_str(name))?;
    if binding.is_undefined() {
        return Err(Error::from(format!("Missing binding {name}")));
    }
    Ok(binding)
}

fn serialize(value: &Value) -> Result<JsValue> {
    Ok(value.serialize(&serde_wasm_bindgen::Serializer::json_compatible())?)
}

async fn call(receiver: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue> {
    let function = Reflect::get(receiver, &JsValue::from_str(method))?.dyn_into::<Function>()?;
    let args = args.iter().collect::<worker::js_sys::Array>();
    let promise = function.apply(receiver, &args)?.dyn_into::<Promise>()?;
    Ok(JsFuture::from(promise).await?)
}

async fn browse(env: &Env, input: &str) -> Result<String> {
    let url = Url::parse(input)?;
    let origin = url.origin().ascii_serialization();
    let allowed = env.var("BROWSER_ORIGINS")?.to_string();
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !allowed.split(',').any(|value| value.trim() == origin)
    {
        return Ok("Browser URL is outside the configured HTTPS origins".into());
    }

    let origin_pattern = origin
        .replace('.', "\\.")
        .replace('[', "\\[")
        .replace(']', "\\]");
    let options = json!({
        "url": url.as_str(),
        "allowRequestPattern": [format!("^{origin_pattern}/")],
        "gotoOptions": { "timeout": 30000 }
    });
    let browser = binding(env, "BROWSER")?;
    let result = call(
        &browser,
        "quickAction",
        &[JsValue::from_str("markdown"), serialize(&options)?],
    )
    .await?;
    let response: worker::web_sys::Response = result.dyn_into()?;
    let mut response = worker::Response::from(response);
    if !(200..300).contains(&response.status_code()) {
        return Err(Error::from(
            "Browser Run did not return a successful response",
        ));
    }
    let result: Value = response.json().await?;
    let mut output = result["result"]
        .as_str()
        .ok_or_else(|| Error::from("Browser Run did not return markdown"))?
        .to_owned();
    limit_text(&mut output);
    Ok(output)
}

fn account(env: &Env) -> Result<String> {
    Ok(env.var("CLOUDFLARE_ACCOUNT_ID")?.to_string())
}

async fn post_json(
    id: &TraceId,
    operation: &'static str,
    url: &str,
    headers: Headers,
    body: &Value,
) -> Result<worker::Response> {
    headers.set("Content-Type", "application/json")?;
    headers.set(HEADER, id.as_str())?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_body(Some(serde_json::to_string(body)?.into()))
        .with_redirect(RequestRedirect::Manual);
    let start = trace::now();
    let response = Fetch::Request(Request::new_with_init(url, &init)?)
        .send()
        .await;
    let result = response.as_ref().map_or(TraceResult::Failure, |response| {
        TraceResult::Http(response.status_code())
    });
    trace::event(id, "http.upstream", operation, result, start);
    response
}

fn text<'a>(input: &'a Value, field: &str) -> Result<&'a str> {
    input[field]
        .as_str()
        .filter(|value| value.len() <= MAX_TOOL_TEXT)
        .ok_or_else(|| Error::from(format!("Expected bounded string field {field}")))
}

fn key(input: &Value) -> Result<&str> {
    let key = text(input, "key")?;
    if valid_id(key) {
        return Ok(key);
    }
    Err(Error::from("Invalid storage key"))
}

fn limit_text(text: &mut String) {
    if text.len() > MAX_TOOL_TEXT {
        text.truncate(text.floor_char_boundary(MAX_TOOL_TEXT));
    }
}
