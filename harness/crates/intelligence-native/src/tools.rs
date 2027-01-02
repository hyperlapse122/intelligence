use std::time::{Duration, Instant};

use intelligence_core::memory;
use intelligence_core::provider::{EMBEDDINGS, End, Provider, REPLY_LIMIT, Reply, embedding};
use intelligence_core::stream::Completion;
use intelligence_core::trace::{HEADER, TraceId, TraceResult};
use intelligence_database::{
    orm::{DatabaseConnection, DatabaseTransaction, DbErr},
    service_store::Store,
};
use reqwest::{RequestBuilder, Url, redirect};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::{App, trace};

const EMBEDDING_LIMIT: usize = 262_144;
const TOOL_LIMIT: usize = 16_384;
/// A call and its fallback must end before the lease of the step does.
const MODEL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
struct Key {
    key: String,
}

#[derive(Deserialize)]
struct Entry {
    key: String,
    value: Value,
}

#[derive(Deserialize)]
struct Query {
    query: String,
}

#[derive(Deserialize)]
struct Page {
    url: String,
}

#[derive(Deserialize)]
struct Embeddings {
    data: Vec<Embedding>,
}

#[derive(Deserialize)]
struct Embedding {
    embedding: Vec<f32>,
}

/// What a tool changes in the database, saved together with the run.
pub(super) enum Write {
    Memory {
        key: String,
        value: Value,
        embedding: Option<(String, Vec<f32>)>,
    },
    Artifact {
        key: String,
        value: Value,
        object_key: Option<String>,
    },
}
impl Write {
    pub(super) async fn save(self, db: &Store<'_, DatabaseTransaction>) -> Result<(), String> {
        match self {
            Self::Memory {
                key,
                value,
                embedding,
            } => db.remember(&key, value, embedding).await,
            Self::Artifact {
                key,
                value,
                object_key,
            } => db.put_artifact(&key, value, object_key).await,
        }
        .map_err(storage_error)
    }
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|_| "Invalid tool arguments".into())
}

fn checked(value: &str, limit: usize) -> Result<&str, String> {
    if value.trim().is_empty() || value.len() > limit || value.contains('\0') {
        return Err("Invalid tool argument length or content".into());
    }
    Ok(value)
}

fn storage_error(_: DbErr) -> String {
    "Tool storage operation failed".into()
}

async fn response_bytes(request: RequestBuilder, limit: usize) -> Result<Vec<u8>, String> {
    let response = request
        .send()
        .await
        .map_err(|_| "Upstream request failed")?;
    read_bounded(response, limit).await
}

async fn upstream(
    id: &TraceId,
    operation: &'static str,
    request: RequestBuilder,
) -> Result<reqwest::Response, String> {
    let start = Instant::now();
    let response = request.header(HEADER, id.as_str()).send().await;
    let result = response.as_ref().map_or(TraceResult::Failure, |response| {
        TraceResult::Http(response.status().as_u16())
    });
    trace::event(id, "http.upstream", operation, result, start);
    response.map_err(|_| "Upstream request failed".into())
}

async fn read_bounded(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!(
            "Upstream returned HTTP {}",
            response.status().as_u16()
        ));
    }
    read_body(response, limit).await
}

async fn read_body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Upstream response interrupted")?
    {
        if body.len() + chunk.len() > limit {
            return Err("Upstream response exceeded the size limit".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

impl App {
    /// A key travels only to the address of its own provider.
    fn provider_request(
        &self,
        provider: Provider,
        path: &str,
        body: &Value,
    ) -> Result<RequestBuilder, String> {
        let upstream = self
            .providers
            .get(&provider)
            .ok_or("Provider is not configured")?;
        let url = upstream
            .address
            .join(path)
            .map_err(|_| "Invalid provider URL")?;
        let request = self.http.post(url).json(body);
        Ok(match provider {
            Provider::Anthropic => request
                .header("x-api-key", &upstream.key)
                .header("anthropic-version", Provider::ANTHROPIC_VERSION),
            Provider::OpenRouter => request.bearer_auth(&upstream.key),
        })
    }

    /// One request to one model. An error means that nothing was sent.
    async fn model_call(
        &self,
        id: &TraceId,
        operation: &'static str,
        provider: Provider,
        body: &Value,
        sink: Option<&tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Reply, String> {
        let start = Instant::now();
        let request = self
            .provider_request(provider, provider.completions(), &provider.encode(body)?)?
            .timeout(MODEL_TIMEOUT);
        let response = request.header(HEADER, id.as_str()).send().await;
        let result = response.as_ref().map_or(TraceResult::Failure, |response| {
            TraceResult::Http(response.status().as_u16())
        });
        trace::event(id, "http.upstream", operation, result, start);
        let mut response = match response {
            Ok(response) => response,
            Err(error) if error.is_connect() || error.is_builder() => {
                return Err("Upstream request failed".into());
            }
            Err(_) => return Ok(End::Uncertain.into()),
        };
        let status = response.status();
        let Some(sink) = sink.filter(|_| status.is_success()) else {
            let limit = if status.is_success() {
                REPLY_LIMIT
            } else {
                TOOL_LIMIT
            };
            // An answer that did not arrive whole reads like none at all.
            let bytes = read_body(response, limit).await.unwrap_or_default();
            let model = body["model"].as_str().unwrap_or_default();
            return Ok(provider.reply(model, status.as_u16(), &bytes));
        };
        let mut decoder = Completion::new(provider);
        let mut listening = true;
        // The decoder knows whether the answer was whole when the connection ended.
        while !decoder.ended()
            && let Ok(Some(chunk)) = response.chunk().await
        {
            let delta = decoder.push(&chunk);
            // A reader that left or fell behind gets the whole answer from the saved run.
            if listening && !delta.is_empty() {
                listening = sink
                    .try_send(format!("{}\n", json!({"delta":delta})))
                    .is_ok();
            }
        }
        Ok(decoder.finish())
    }

    pub(super) async fn complete(
        &self,
        id: &TraceId,
        mut body: Value,
        target: &intelligence_core::routing::Target,
        sink: Option<&tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Reply, String> {
        let provider = target.provider;
        target.prepare(&mut body)?;
        body["stream"] = json!(sink.is_some());
        let reply = self
            .model_call(id, "model.primary", provider, &body, sink)
            .await?;
        let Some(fallback) = target.fallback_for(&reply) else {
            return Ok(reply);
        };
        body["model"] = json!(fallback);
        self.model_call(id, "model.fallback", provider, &body, sink)
            .await
    }

    /// The vector with the model that made it, or `None` in a deployment without embeddings.
    async fn embed(&self, id: &TraceId, input: &str) -> Result<Option<(&str, Vec<f32>)>, String> {
        let Some(model) = self.embedding_model.as_deref() else {
            return Ok(None);
        };
        let request = self.provider_request(
            Provider::OpenRouter,
            EMBEDDINGS,
            &embedding(model, input, None),
        )?;
        let bytes =
            read_bounded(upstream(id, "embedding", request).await?, EMBEDDING_LIMIT).await?;
        let response: Embeddings =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid embedding response")?;
        let [embedding] = response.data.as_slice() else {
            return Err("Expected one embedding".into());
        };
        if embedding.embedding.len() > 16_000
            || embedding.embedding.iter().any(|value| !value.is_finite())
            || embedding.embedding.iter().all(|value| *value == 0.0)
        {
            return Err("Invalid embedding values".into());
        }
        Ok(Some((model, embedding.embedding.clone())))
    }

    pub(super) async fn tool(
        &self,
        id: &TraceId,
        db: &Store<'_, DatabaseConnection>,
        run: (&str, i64),
        name: &str,
        arguments: Value,
    ) -> Result<(String, Option<Write>), String> {
        let output = match name {
            "memory_put" => {
                let Entry { key, value } = parse(arguments)?;
                let key = checked(&key, 256)?;
                let text = value.as_str().ok_or("Expected a text memory value")?;
                checked(text, 4096)?;
                let embedding = self.embed(id, text).await?;
                let output = json!({"key": key}).to_string();
                let write = Write::Memory {
                    key: key.into(),
                    value,
                    embedding: embedding.map(|(model, vector)| (model.to_owned(), vector)),
                };
                return Ok((output, Some(write)));
            }
            "memory_get" => {
                let Key { key } = parse(arguments)?;
                let value = db
                    .recall(checked(&key, 256)?)
                    .await
                    .map_err(storage_error)?;
                json!({"found": value.is_some(), "value": value}).to_string()
            }
            "memory_search" => {
                let Query { query } = parse(arguments)?;
                let vector = self.embed(id, checked(&query, 4_096)?).await?;
                let embedding = vector
                    .as_ref()
                    .map(|(model, vector)| (*model, vector.len()));
                let matching = db
                    .matching(&query, embedding)
                    .await
                    .map_err(storage_error)?;
                let nearest = match vector {
                    Some((model, vector)) => {
                        db.nearest(model, vector).await.map_err(storage_error)?
                    }
                    None => Vec::new(),
                };
                let entries = |rows: Vec<(String, Value)>| {
                    rows.into_iter()
                        .map(|(key, value)| {
                            let text = value
                                .as_str()
                                .map_or_else(|| value.to_string(), String::from);
                            json!({"key":key,"value":memory::excerpt(&text)})
                        })
                        .collect()
                };
                json!({"matches": memory::join(entries(nearest), entries(matching))}).to_string()
            }
            "artifact_put" => {
                let Entry { key, value } = parse(arguments)?;
                let key = checked(&key, 256)?;
                let output = json!({"key": key}).to_string();
                let (value, object_key) = self.artifacts.put(db.tenant(), run, value).await?;
                let write = Write::Artifact {
                    key: key.into(),
                    value,
                    object_key,
                };
                return Ok((output, Some(write)));
            }
            "artifact_get" => {
                let Key { key } = parse(arguments)?;
                let value = self.artifacts.get(db, checked(&key, 256)?).await?;
                json!({"found": value.is_some(), "value": value}).to_string()
            }
            "search" => {
                let Query { query } = parse(arguments)?;
                let url = self
                    .search
                    .clone()
                    .ok_or("Search adapter is not configured")?;
                let request = self.http.get(url).query(&[("q", checked(&query, 4_096)?)]);
                let response =
                    read_bounded(upstream(id, "search", request).await?, TOOL_LIMIT).await?;
                let value: Value =
                    serde_json::from_slice(&response).map_err(|_| "Invalid search response")?;
                value.to_string()
            }
            "browse" => {
                let Page { url } = parse(arguments)?;
                self.browse(checked(&url, 8_192)?).await?
            }
            _ => return Err("Unknown tool".into()),
        };
        Ok((output, None))
    }

    async fn browse(&self, input: &str) -> Result<String, String> {
        let url = Url::parse(input).map_err(|_| "Invalid browse URL")?;
        let Some(host) = url.domain() else {
            return Err("Browse requires an allowed HTTPS hostname".into());
        };
        if url.scheme() != "https"
            || url.port_or_known_default() != Some(443)
            || !url.username().is_empty()
            || url.password().is_some()
            || !self.browse_hosts.iter().any(|allowed| allowed == host)
        {
            return Err("Browse requires an allowed HTTPS hostname".into());
        }

        // Pin the addresses checked here so a subsequent DNS answer cannot
        // change the actual destination.
        let addresses = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::net::lookup_host((host, 443)),
        )
        .await
        .map_err(|_| "Browse hostname lookup timed out")?
        .map_err(|_| "Browse hostname lookup failed")?
        .collect::<Vec<_>>();
        if addresses.is_empty() || addresses.iter().any(|address| !public_ip(address.ip())) {
            return Err("Browse host must resolve to public addresses".into());
        }
        let client = reqwest::Client::builder()
            .resolve_to_addrs(host, &addresses)
            .redirect(redirect::Policy::none())
            .no_proxy()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|_| "Browse client unavailable")?;
        let body = response_bytes(client.get(url), TOOL_LIMIT).await?;
        let text = std::str::from_utf8(&body).map_err(|_| "Browse response must be UTF-8")?;
        Ok(text.to_owned())
    }
}

fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, third, _] = ip.octets();
            !(matches!(first, 0 | 10 | 127 | 224..=255)
                || matches!(
                    (first, second),
                    (100, 64..=127) | (169, 254) | (172, 16..=31) | (192, 168) | (198, 18..=19)
                )
                || matches!(
                    (first, second, third),
                    (192, 0, 0 | 2) | (198, 51, 100) | (203, 0, 113)
                ))
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&first)
                && first != 0x2002
                && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                && first != 0x3fff
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::HeaderMap, routing::post};

    #[tokio::test]
    async fn configured_upstream_receives_the_same_trace_id() {
        let router = Router::new().route(
            "/completions",
            post(|headers: HeaderMap| async move { headers[HEADER].to_str().unwrap().to_owned() }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let request = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("http://{address}/completions"));
        let id = TraceId::from_bytes([5; 16]);
        let response = upstream(&id, "model.primary", request).await.unwrap();
        assert_eq!(response.text().await.unwrap(), id.as_str());
        server.abort();
    }
}
