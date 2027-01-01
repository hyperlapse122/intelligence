use anyhow::Result;
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use intelligence_tools::extensions::{execute, execute_with_oauth};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    sync::{Arc, Mutex},
};

type Log = Arc<Mutex<Vec<(String, HeaderMap, Value)>>>;
async fn serve(State(log): State<Log>, headers: HeaderMap, body: Bytes) -> Response {
    if body.is_empty() {
        log.lock()
            .unwrap()
            .push(("DELETE".into(), headers, Value::Null));
        return StatusCode::NO_CONTENT.into_response();
    }
    let request: Value = serde_json::from_slice(&body).unwrap();
    let method = request["method"].as_str().unwrap();
    log.lock()
        .unwrap()
        .push((method.into(), headers, request.clone()));
    let result = match method {
        "initialize" => json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}),
        "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
        "tools/list" if request["params"]["cursor"].is_null() => {
            let msg = json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":[{"name":"hidden"}],"nextCursor":"next"}});
            return (
                [("content-type", "text/event-stream")],
                format!(
                    ": ping\r\n\r\ndata: {{\"jsonrpc\":\"2.0\",\"id\":99}}\n\ndata: {msg}\r\n\r\n"
                ),
            )
                .into_response();
        }
        "tools/list" => json!({"tools":[{"name":"allowed","inputSchema":{"type":"object"}}]}),
        "tools/call" => json!({"content":[{"type":"text","text":"fixture tool output"}]}),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let mut reply =
        axum::Json(json!({"jsonrpc":"2.0","id":request["id"],"result":result})).into_response();
    if method == "initialize" {
        reply
            .headers_mut()
            .insert("mcp-session-id", "test-session".parse().unwrap());
    }
    reply
}
#[tokio::test]
async fn mcp_session_discovery_and_call() -> Result<()> {
    let log = Log::default();
    let app = Router::new()
        .route("/mcp", post(serve).delete(serve))
        .with_state(log.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/mcp", listener.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let config = json!({"mcp":{"fixture":{"url":url,"tools":["allowed"],"oauth":{}}}});
    let authorize = |_: &Value| Ok("Bearer fixture-token".into());
    let list = execute_with_oauth(
        &config,
        "mcp_list",
        &json!({"server":"fixture"}),
        "list",
        authorize,
    )
    .await?;
    assert_eq!(
        serde_json::from_str::<Value>(&list)?,
        json!([{"name":"allowed","inputSchema":{"type":"object"}}])
    );
    let mut args = json!({"server":"fixture","tool":"hidden","input":"{\"value\":3}"});
    assert!(
        execute_with_oauth(&config, "mcp_call", &args, "blocked", authorize)
            .await
            .unwrap_err()
            .to_string()
            .contains("allowlist")
    );
    assert_eq!(log.lock().unwrap().len(), 5);
    args["tool"] = "allowed".into();
    let call = execute_with_oauth(&config, "mcp_call", &args, "mutation", authorize).await?;
    assert_eq!(
        serde_json::from_str::<Value>(&call)?["content"][0]["text"],
        "fixture tool output"
    );
    server.abort();
    let log = log.lock().unwrap();
    assert_eq!(
        log.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/list",
            "DELETE",
            "initialize",
            "notifications/initialized",
            "tools/call",
            "DELETE"
        ]
    );
    for (method, h, body) in log.iter() {
        assert_eq!(h["authorization"], "Bearer fixture-token");
        if method != "initialize" {
            assert_eq!(h["mcp-session-id"], "test-session");
            assert_eq!(h["mcp-protocol-version"], "2025-06-18");
        }
        if method == "tools/call" {
            assert_eq!(
                h["idempotency-key"],
                format!("{:x}", Sha256::digest(b"mutation"))
            );
            assert_eq!(
                body["params"],
                json!({"name":"allowed","arguments":{"value":3}})
            );
        }
    }
    assert_eq!(log[3].2["params"]["cursor"], "next");
    Ok(())
}
#[tokio::test]
async fn skills_require_approval_and_digest() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("SKILL.md");
    let content = "# Approved skill\n";
    fs::write(&path, content)?;
    let config = json!({"skills":{"approved":{"path":path,"sha256":format!("{:x}",Sha256::digest(content))}}});
    let args = json!({"name":"approved"});
    assert_eq!(
        execute(&config, "skill_list", &json!({}), "list").await?,
        r#"["approved"]"#
    );
    assert_eq!(
        execute(&config, "skill_read", &args, "read").await?,
        content
    );
    assert!(
        execute(&config, "skill_read", &json!({"name":"unknown"}), "read")
            .await
            .unwrap_err()
            .to_string()
            .contains("allowlist")
    );
    fs::write(path, "changed")?;
    assert!(
        execute(&config, "skill_read", &args, "read")
            .await
            .unwrap_err()
            .to_string()
            .contains("digest")
    );
    Ok(())
}
