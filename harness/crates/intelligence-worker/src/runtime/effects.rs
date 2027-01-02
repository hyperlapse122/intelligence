use intelligence_core::space::valid_id;
use intelligence_core::{
    Command, Effect, memory,
    provider::{EMBEDDINGS, End, Provider, REPLY_LIMIT, Reply, embedding},
    stream::Completion,
    trace::{HEADER, TraceId, TraceResult},
};
use intelligence_database::{
    d1::{Embedder, Found, PLACES, Store},
    orm::DbErr,
};
use sha2::{Digest, Sha256};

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
/// What the Vectorize index was created with.
const DIMENSIONS: u32 = 768;
/// How many vectors a query asks for. Some are out of date, and a search drops them.
const HITS: u32 = 50;
const MAX_REPAIRED_SPACES: u64 = 100;

pub async fn execute(
    env: &Env,
    db: &Store,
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
            let sink = (!sink.is_undefined()).then_some(&sink);
            let provider = target.provider;
            let mut reply = complete(env, trace, "model.primary", provider, &body, sink).await?;
            if let Some(fallback) = target.fallback_for(&reply) {
                body["model"] = json!(fallback);
                reply = complete(env, trace, "model.fallback", provider, &body, sink).await?;
            }
            Ok(Command::Model { reply })
        }
        Effect::Tool {
            name, arguments, ..
        } => {
            let output = tool(env, db, &name, &arguments, trace).await?;
            Ok(Command::Tool { output })
        }
    }
}

async fn tool(env: &Env, db: &Store, name: &str, input: &Value, trace: &TraceId) -> Result<String> {
    let tenant = db.tenant();
    match name {
        "memory_put" => {
            let key = key(input)?;
            let value = text(input, "value")?;
            let Some(model) = embedding_model(env)? else {
                let id = db
                    .remember(key, value)
                    .await
                    .map_err(super::storage_error)?;
                // A vector of the earlier text would take a place in the index. A search drops it anyway.
                let _ = forget(env, &id).await;
                return Ok("Saved memory".into());
            };
            let embedder = embedder(&model);
            let vector = embed(env, embedder, value, trace).await?;
            db.remember_indexed(embedder, key, value, async |id| {
                upsert(env, db, embedder, id, &vector).await
            })
            .await
            .map_err(super::storage_error)?;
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

/// One request to one model. An error means that nothing was sent.
async fn complete(
    env: &Env,
    trace: &TraceId,
    operation: &'static str,
    provider: Provider,
    body: &Value,
    sink: Option<&JsValue>,
) -> Result<Reply> {
    let request = provider.encode(body).map_err(Error::from)?;
    let (url, headers) = gateway(env, provider, provider.completions())?;
    // Fetch does not tell whether a request without an answer arrived, so it may have.
    let Ok(mut response) = post_json(trace, operation, &url, headers, &request).await else {
        return Ok(End::Uncertain.into());
    };
    let status = response.status_code();
    let success = (200..300).contains(&status);
    let Some(sink) = sink.filter(|_| success) else {
        let limit = if success { REPLY_LIMIT } else { MAX_TOOL_TEXT };
        let bytes = read_body(&mut response, limit).await;
        let model = body["model"].as_str().unwrap_or_default();
        return Ok(provider.reply(model, status, &bytes));
    };
    let mut decoder = Completion::new(provider);
    let mut listening = true;
    if let Ok(mut chunks) = response.stream() {
        // The decoder knows whether the answer was whole when the connection ended.
        while !decoder.ended()
            && let Some(Ok(chunk)) = chunks.next().await
        {
            let delta = decoder.push(&chunk);
            // A reader that left gets the whole answer from the saved run.
            if listening && !delta.is_empty() {
                let delta = JsValue::from_str(&delta);
                listening = call(sink, "emit", &[delta]).await.is_ok();
            }
        }
    }
    Ok(decoder.finish())
}

/// Nothing unless all of it arrived, because a part reads like an answer that got lost.
async fn read_body(response: &mut worker::Response, limit: usize) -> Vec<u8> {
    let mut body = Vec::new();
    let Ok(mut chunks) = response.stream() else {
        return body;
    };
    while let Some(chunk) = chunks.next().await {
        match chunk {
            Ok(chunk) if body.len() + chunk.len() <= limit => body.extend(chunk),
            _ => return Vec::new(),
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
    // Without a stored key the gateway would pay for the call with the credits of the account.
    headers.set("cf-aig-no-wholesale", "true")?;
    // A repeated call can be paid twice.
    headers.set("cf-aig-max-attempts", "1")?;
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

/// Nothing in a deployment that finds memory by its words.
fn embedding_model(env: &Env) -> Result<Option<String>> {
    let model = env.var("INTELLIGENCE_EMBEDDING_MODEL")?.to_string();
    Ok((!model.is_empty()).then_some(model))
}

fn embedder(model: &str) -> Embedder<'_> {
    Embedder {
        model,
        width: DIMENSIONS,
    }
}

/// The part of the index that holds the comparable vectors of one space, so that others take no
/// place among the nearest. A name has at most 64 bytes.
fn namespace(db: &Store, embedder: Embedder<'_>) -> String {
    let name = json!([db.tenant(), embedder.model, embedder.width]).to_string();
    format!("{:x}", Sha256::digest(name))
}

async fn upsert(
    env: &Env,
    db: &Store,
    embedder: Embedder<'_>,
    id: &str,
    vector: &[f32],
) -> std::result::Result<(), DbErr> {
    let vectors =
        json!([{"id":format!("memory-{id}"),"namespace":namespace(db, embedder),"values":vector}]);
    let sent = async {
        let index = binding(env, "SEARCH")?;
        call(&index, "upsert", &[serialize(&vectors)?]).await
    };
    sent.await
        .map_err(|_: Error| DbErr::Custom("Index unavailable".into()))?;
    Ok(())
}

async fn forget(env: &Env, id: &str) -> Result<()> {
    let ids = serialize(&json!([format!("memory-{id}")]))?;
    call(&binding(env, "SEARCH")?, "deleteByIds", &[ids]).await?;
    Ok(())
}

async fn embed(
    env: &Env,
    embedder: Embedder<'_>,
    input: &str,
    trace: &TraceId,
) -> Result<Vec<f32>> {
    let (url, headers) = gateway(env, Provider::OpenRouter, EMBEDDINGS)?;
    let request = embedding(embedder.model, input, Some(embedder.width));
    let mut response = post_json(trace, "embedding", &url, headers, &request).await?;
    if !(200..300).contains(&response.status_code()) {
        return Err(Error::from("Gateway embedding failed"));
    }
    let data: Value = response.json().await?;
    let vector: Vec<f32> = serde_json::from_value(data["data"][0]["embedding"].clone())?;
    if vector.len() != embedder.width as usize
        || !vector.iter().all(|v| v.is_finite())
        || vector.iter().all(|v| *v == 0.)
    {
        return Err(Error::from("Invalid embedding"));
    }
    Ok(vector)
}

/// One waiting row per space, with at most four embedding requests in flight.
pub(super) async fn repair_all(
    env: &Env,
    db: &intelligence_database::orm::DatabaseConnection,
    trace: &TraceId,
) -> Result<worker::Response> {
    let Some(model) = embedding_model(env)? else {
        return worker::Response::empty();
    };
    let embedder = embedder(&model);
    let spaces = Store::pending(db, embedder, MAX_REPAIRED_SPACES)
        .await
        .map_err(super::storage_error)?;
    let failures = futures_util::stream::iter(&spaces)
        .map(|space| repair(env, space, embedder, trace))
        .buffer_unordered(4)
        .filter(|result| std::future::ready(result.is_err()))
        .count()
        .await;
    if failures > 0 {
        return Err(Error::from("Index repair incomplete"));
    }
    worker::Response::empty()
}

async fn repair(env: &Env, db: &Store, embedder: Embedder<'_>, trace: &TraceId) -> Result<()> {
    // Repair at most one waiting entry per search, even after an isolate restart.
    let waiting = db.pending_index(embedder).await;
    if let Some((key, value, id)) = waiting.map_err(super::storage_error)? {
        let vector = embed(env, embedder, &value, trace).await?;
        db.index(embedder, &key, &value, &id, async |id| {
            upsert(env, db, embedder, id, &vector).await
        })
        .await
        .map_err(super::storage_error)?;
    }
    Ok(())
}

async fn search(env: &Env, db: &Store, query: &str, trace: &TraceId) -> Result<String> {
    let model = embedding_model(env)?;
    let embedder = model.as_deref().map(embedder);
    let mut near = match embedder {
        Some(embedder) => {
            // The entry keeps waiting, and its words find it until then.
            let _ = repair(env, db, embedder, trace).await;
            let vector = embed(env, embedder, query, trace).await?;
            nearest(env, db, embedder, &vector).await?
        }
        None => Vec::new(),
    };
    let words = db.matching(query, &near).await;
    let words = words.map_err(super::storage_error)?;
    near.truncate(PLACES);
    let entries = |rows: Vec<Found>| {
        rows.into_iter()
            .map(|(id, score, key, value)| {
                json!({"id":id,"score":score,"metadata":{"key":key,"text":memory::excerpt(&value)}})
            })
            .collect()
    };
    let results = memory::join(entries(near), entries(words));
    Ok(json!({"count":results.len(),"matches":results}).to_string())
}

async fn nearest(
    env: &Env,
    db: &Store,
    embedder: Embedder<'_>,
    vector: &[f32],
) -> Result<Vec<Found>> {
    let index = binding(env, "SEARCH")?;
    let options = json!({"namespace":namespace(db, embedder),"topK":HITS,"returnMetadata":"none"});
    let query = [Float32Array::from(vector).into(), serialize(&options)?];
    let matches: Value = serde_wasm_bindgen::from_value(call(&index, "query", &query).await?)?;
    let hits = matches["matches"]
        .as_array()
        .ok_or("Missing vector matches")?
        .iter()
        .filter_map(|hit| Some((hit["id"].as_str()?.to_owned(), hit["score"].as_f64()?)))
        .collect::<Vec<_>>();
    db.ranked_memory(embedder, &hits)
        .await
        .map_err(super::storage_error)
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
