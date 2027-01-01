use std::time::Instant;

use super::ToolStore;
use intelligence_core::trace::{HEADER, TraceId, TraceResult};
use reqwest::{RequestBuilder, Url, redirect};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::{App, trace};

const PROVIDER_LIMIT: usize = 262_144;
const TOOL_LIMIT: usize = 16_384;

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

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|_| "Invalid tool arguments".into())
}

fn checked(value: &str, limit: usize) -> Result<&str, String> {
    if value.trim().is_empty() || value.len() > limit || value.contains('\0') {
        return Err("Invalid tool argument length or content".into());
    }
    Ok(value)
}

fn storage_error(_: intelligence_database::orm::DbErr) -> String {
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

async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!(
            "Upstream returned HTTP {}",
            response.status().as_u16()
        ));
    }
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
    fn provider_request(&self, route: &str, body: &Value) -> Result<RequestBuilder, String> {
        let route = if self.gateway
            && route == "chat/completions"
            && intelligence_core::routing::compatible(body)
        {
            "../compat/chat/completions"
        } else {
            route
        };
        let url = self
            .provider
            .join(route)
            .map_err(|_| "Invalid provider URL")?;
        let mut request = self.http.post(url).json(body);
        if let Some(key) = &self.provider_key {
            request = if self.gateway {
                request
                    .header("cf-aig-authorization", format!("Bearer {key}"))
                    .header("cf-aig-byok-alias", "default")
                    .header("cf-aig-skip-cache", "true")
                    .header("cf-aig-collect-log", "false")
            } else {
                request.bearer_auth(key)
            };
        }
        Ok(request)
    }

    pub(super) async fn complete(
        &self,
        id: &TraceId,
        mut body: Value,
        target: &intelligence_core::routing::Target,
        sink: Option<&tokio::sync::mpsc::Sender<String>>,
    ) -> Result<Value, String> {
        target.prepare(&mut body)?;
        body["stream"] = json!(sink.is_some());
        let mut response = upstream(
            id,
            "model.primary",
            self.provider_request("chat/completions", &body)?,
        )
        .await?;
        if let Some(fallback) = target.fallback_for(response.status().as_u16()) {
            body["model"] = json!(fallback);
            response = upstream(
                id,
                "model.fallback",
                self.provider_request("chat/completions", &body)?,
            )
            .await
            .map_err(|_| "Fallback unavailable")?;
        }
        if let Some(sink) = sink {
            if !response.status().is_success() {
                return Err("Gateway stream unavailable".into());
            }
            let mut decoder = intelligence_core::stream::Completion::default();
            while let Some(chunk) = response.chunk().await.map_err(|_| "Interrupted stream")? {
                let delta = decoder.push(&chunk)?;
                if !delta.is_empty() {
                    sink.try_send(format!("{}\n", json!({"delta":delta})))
                        .map_err(|_| "Stream consumer unavailable")?;
                }
            }
            return decoder.finish().map_err(String::from);
        }
        let bytes = read_bounded(response, PROVIDER_LIMIT).await?;
        serde_json::from_slice(&bytes).map_err(|_| "Invalid completion response".into())
    }

    async fn embed(&self, id: &TraceId, input: &str) -> Result<Vec<f32>, String> {
        let request = self.provider_request(
            "embeddings",
            &json!({"model": self.embedding_model, "input": input, "encoding_format": "float"}),
        )?;
        let bytes = read_bounded(upstream(id, "embedding", request).await?, PROVIDER_LIMIT).await?;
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
        Ok(embedding.embedding.clone())
    }

    pub(super) async fn tool(
        &self,
        id: &TraceId,
        db: &ToolStore<'_>,
        run: (&str, i64),
        name: &str,
        arguments: Value,
    ) -> Result<String, String> {
        match name {
            "memory_put" => {
                let Entry { key, value } = parse(arguments)?;
                let key = checked(&key, 256)?;
                let text = value.as_str().ok_or("Expected a text memory value")?;
                checked(text, 4096)?;
                let vector = self.embed(id, text).await?;
                db.remember(key, value, &self.embedding_model, vector)
                    .await
                    .map_err(storage_error)?;
                Ok(json!({"key": key}).to_string())
            }
            "memory_get" => {
                let Key { key } = parse(arguments)?;
                let value = db
                    .recall(checked(&key, 256)?)
                    .await
                    .map_err(storage_error)?;
                Ok(json!({"found": value.is_some(), "value": value}).to_string())
            }
            "memory_search" => {
                let Query { query } = parse(arguments)?;
                let vector = self.embed(id, checked(&query, 4_096)?).await?;
                let rows = db
                    .search(&self.embedding_model, vector)
                    .await
                    .map_err(storage_error)?;
                let mut entries = Vec::new();
                for (key, value) in rows {
                    entries.push(json!({"key":key,"value":value}));
                    if json!({"matches": entries}).to_string().len() > 8192 {
                        entries.pop();
                        break;
                    }
                }
                Ok(json!({"matches": entries}).to_string())
            }
            "artifact_put" => {
                let Entry { key, value } = parse(arguments)?;
                let key = checked(&key, 256)?;
                self.artifacts.put(db, run, key, value).await?;
                Ok(json!({"key": key}).to_string())
            }
            "artifact_get" => {
                let Key { key } = parse(arguments)?;
                let value = self.artifacts.get(db, checked(&key, 256)?).await?;
                Ok(json!({"found": value.is_some(), "value": value}).to_string())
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
                Ok(value.to_string())
            }
            "browse" => {
                let Page { url } = parse(arguments)?;
                self.browse(checked(&url, 8_192)?).await
            }
            _ => Err("Unknown tool".into()),
        }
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
