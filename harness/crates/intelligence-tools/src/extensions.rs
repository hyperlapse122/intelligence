//! Digest-pinned skills and allowlisted MCP Streamable HTTP calls.
use crate::digest;
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Response, Url, header::HeaderMap};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
    path::Path,
    time::Duration,
};

const MAX: usize = 256 * 1024;
const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
fn string(v: &Value) -> Result<&str> {
    v.as_str().context("Expected a string")
}
fn skill(policy: &Value) -> Result<String> {
    let path = Path::new(string(&policy["path"])?);
    let pin = string(&policy["sha256"])?;
    ensure!(
        path.is_absolute() && path.file_name().is_some_and(|s| s == "SKILL.md") && path.is_file(),
        "Expected an absolute SKILL.md file path"
    );
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(MAX as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX, "Configured skill file is too large");
    ensure!(
        digest(&data) == pin,
        "Configured skill file no longer matches its digest"
    );
    Ok(String::from_utf8(data)?)
}
pub async fn execute(config: &Value, name: &str, args: &Value, key: &str) -> Result<String> {
    execute_with_oauth(config, name, args, key, |_| {
        bail!("MCP OAuth authorization required")
    })
    .await
}
/// Supply the trusted token's authorization_header method bound to its approved policy.
pub async fn execute_with_oauth(
    config: &Value,
    name: &str,
    args: &Value,
    key: &str,
    authorize: impl FnOnce(&Value) -> Result<String>,
) -> Result<String> {
    let configured = |group: &str, id: &str| {
        config[group]
            .get(id)
            .filter(|v| v.is_object())
            .context("Extension is outside the configured allowlist")
    };
    match name {
        "skill_list" => {
            let mut names: Vec<_> = config["skills"]
                .as_object()
                .into_iter()
                .flat_map(|s| s.keys())
                .collect();
            names.sort();
            return Ok(json!(names).to_string());
        }
        "skill_read" => return skill(configured("skills", string(&args["name"])?)?),
        "mcp_list" | "mcp_call" => (),
        _ => bail!("Unknown extension tool"),
    }
    let policy = configured("mcp", string(&args["server"])?)?;
    let allowed = policy["tools"]
        .as_array()
        .context("MCP server needs an explicit tool list")?;
    ensure!(
        allowed
            .iter()
            .all(|v| v.as_str().is_some_and(|s| !s.is_empty())),
        "Invalid tool list"
    );
    let call = if name == "mcp_call" {
        ensure!(
            allowed.contains(&args["tool"]),
            "MCP tool is outside the configured allowlist"
        );
        let input: Value = serde_json::from_str(string(&args["input"])?)?;
        ensure!(input.is_object(), "MCP tool input must be a JSON object");
        Some(json!({"name":args["tool"],"arguments":input}))
    } else {
        None
    };
    let raw = string(&policy["url"])?;
    let url = Url::parse(raw)?;
    let authority = raw
        .split_once("://")
        .context("Invalid endpoint")?
        .1
        .split(['/', '?'])
        .next()
        .unwrap_or_default();
    ensure!(
        !raw.bytes()
            .any(|b| b <= 32 || b == 127 || b == b'\\' || b == b'#')
            && !authority.is_empty()
            && !authority.contains('@')
            && url.has_host()
            && (url.scheme() == "https"
                || url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
                    && (authority.split(':').next() == Some("127.0.0.1")
                        || authority.starts_with("[::1]"))),
        "Expected HTTPS or numeric loopback HTTP"
    );
    let mut headers = HeaderMap::new();
    headers.insert("accept", "application/json, text/event-stream".parse()?);
    ensure!(
        policy.get("oauth_token").is_none(),
        "OAuth tokens must be supplied separately"
    );
    if policy.get("oauth").is_some() {
        ensure!(
            policy.get("token_env").is_none(),
            "Configure one authentication method"
        );
        headers.insert("authorization", authorize(policy)?.parse()?);
    } else if let Some(var) = policy.get("token_env") {
        let token = std::env::var(string(var)?)?;
        ensure!(
            (1..=8192).contains(&token.len())
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._~+/=-".contains(&b)),
            "Invalid MCP bearer token"
        );
        headers.insert("authorization", format!("Bearer {token}").parse()?);
    }
    let http = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let mut client = Mcp {
        http,
        url,
        headers,
        id: 0,
    };
    let (init,headers)=client.post("initialize",json!({"protocolVersion":VERSIONS[0],"capabilities":{},"clientInfo":{"name":"Intelligence","version":"0.1.0"}}),None).await?;
    let version = string(&init["protocolVersion"])?;
    ensure!(
        VERSIONS.contains(&version) && init["capabilities"].get("tools").is_some(),
        "Unsupported MCP protocol or missing tools capability"
    );
    client
        .headers
        .insert("mcp-protocol-version", version.parse()?);
    if let Some(id) = headers.get("mcp-session-id") {
        ensure!(
            (1..=256).contains(&id.len()) && id.as_bytes().iter().all(u8::is_ascii_graphic),
            "Invalid MCP session ID"
        );
        client.headers.insert("mcp-session-id", id.clone());
    }
    let result = async {
        client
            .post("notifications/initialized", Value::Null, None)
            .await?;
        if let Some(params) = call {
            Ok(client
                .post("tools/call", params, Some(digest(key.as_bytes())))
                .await?
                .0
                .to_string())
        } else {
            client.list(allowed).await
        }
    }
    .await;
    if client.headers.contains_key("mcp-session-id") {
        let _ = client
            .http
            .delete(client.url)
            .headers(client.headers)
            .timeout(Duration::from_secs(2))
            .send()
            .await;
    }
    result
}
struct Mcp {
    http: Client,
    url: Url,
    headers: HeaderMap,
    id: u64,
}
impl Mcp {
    async fn list(&mut self, allowed: &[Value]) -> Result<String> {
        let mut seen = HashSet::new();
        let mut found = BTreeMap::new();
        let mut params = json!({});
        for _ in 0..32 {
            let (result, _) = self.post("tools/list", params, None).await?;
            for tool in result["tools"].as_array().context("Invalid tool list")? {
                let name = string(&tool["name"])?;
                if allowed.contains(&tool["name"]) {
                    found.insert(name.to_owned(), tool.clone());
                }
            }
            if result["nextCursor"].is_null() {
                return Ok(json!(found.into_values().collect::<Vec<_>>()).to_string());
            }
            let next = string(&result["nextCursor"])?;
            ensure!(
                !next.is_empty() && seen.insert(next.to_owned()),
                "Invalid tool list cursor"
            );
            params = json!({"cursor":next});
        }
        bail!("MCP tool list exceeded the page limit")
    }
    async fn post(
        &mut self,
        method: &str,
        params: Value,
        key: Option<String>,
    ) -> Result<(Value, HeaderMap)> {
        let mut message = json!({"jsonrpc":"2.0","method":method});
        let notification = method == "notifications/initialized";
        if !notification {
            self.id += 1;
            message["id"] = self.id.into();
            message["params"] = params;
        }
        let body = message.to_string();
        ensure!(body.len() <= MAX, "MCP request is too large");
        let mut req = self
            .http
            .post(self.url.clone())
            .headers(self.headers.clone())
            .header("content-type", "application/json")
            .body(body);
        if let Some(k) = key {
            req = req.header("idempotency-key", k);
        }
        let response = req
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("MCP endpoint is unavailable"))?;
        ensure!(
            response.status().is_success(),
            "MCP endpoint returned HTTP {}",
            response.status()
        );
        let headers = response.headers().clone();
        if notification {
            ensure!(
                response.status() == 202,
                "MCP server did not accept the notification"
            );
            return Ok((Value::Null, headers));
        }
        let mut doc = reply(response, self.id).await?;
        if !doc["error"].is_null() {
            bail!(
                "MCP request failed with RPC code {}",
                doc["error"]["code"]
                    .as_i64()
                    .map(|v| v.to_string())
                    .unwrap_or("unknown".into())
            )
        }
        ensure!(doc["result"].is_object(), "Invalid MCP result");
        Ok((doc["result"].take(), headers))
    }
}
async fn reply(mut response: Response, id: u64) -> Result<Value> {
    let mime = response
        .headers()
        .get("content-type")
        .context("Missing content type")?
        .to_str()?
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    ensure!(
        matches!(mime.as_str(), "application/json" | "text/event-stream"),
        "Unsupported MCP content type"
    );
    let matches = |doc: &Value| {
        doc["jsonrpc"] == "2.0" && doc["id"].as_u64() == Some(id) && doc.get("method").is_none()
    };
    let mut bytes = Vec::new();
    let mut event = Vec::new();
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("MCP response unavailable"))?
    {
        size += chunk.len();
        ensure!(size <= MAX, "MCP response exceeded the size limit");
        if mime == "application/json" {
            bytes.extend_from_slice(&chunk);
            continue;
        }
        for b in chunk {
            if b != b'\n' {
                bytes.push(b);
                continue;
            }
            let line = bytes.strip_suffix(b"\r").unwrap_or(&bytes);
            if let Some(data) = line.strip_prefix(b"data:") {
                event.extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                event.push(b'\n');
            } else if line.is_empty() && !event.is_empty() {
                if !event.trim_ascii().is_empty() {
                    let doc = serde_json::from_slice(&event)?;
                    if matches(&doc) {
                        return Ok(doc);
                    }
                }
                event.clear();
            }
            bytes.clear();
        }
    }
    if mime == "application/json" {
        let doc = serde_json::from_slice(&bytes)?;
        if matches(&doc) {
            return Ok(doc);
        }
    }
    bail!("MCP response did not contain the requested JSON-RPC reply")
}
