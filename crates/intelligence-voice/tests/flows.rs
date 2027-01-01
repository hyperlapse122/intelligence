use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use intelligence_voice::{dialogue::Dialogue, evidence::Evidence, journal::Journal};
use serde_json::json;
use sha2::Sha256;
fn signed(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[test]
fn pcmu_interrupt_clears_queued_audio_and_rejects_duplicate_chunk() {
    let mut dialogue = Dialogue::default();
    let frame = STANDARD.encode(vec![0u8; 160]);
    dialogue.inbound(1, &frame).unwrap();
    assert!(dialogue.inbound(1, &frame).is_err());
    dialogue.response("response");
    dialogue
        .audio("response", "item", &STANDARD.encode(vec![1u8; 320]))
        .unwrap();
    assert_eq!(dialogue.next_packet("mark").unwrap()["event"], "media");
    let actions = dialogue.speech_started();
    assert_eq!(actions[0]["event"], "clear");
    assert_eq!(actions[1]["audio_end_ms"], 20);
    assert!(dialogue.next_packet("mark").is_none());
    assert!(!dialogue.acknowledged("mark"));
}
#[tokio::test]
async fn signed_callback_claim_and_evidence_expiry() {
    let db = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    let journal = Journal::open(db, "account", "07012345678").await.unwrap();
    let operation = "a".repeat(64);
    journal
        .reserve(&operation, "01012345678", 100)
        .await
        .unwrap();
    let origin = "https://example.test";
    let path = format!("/voice/{operation}");
    let fields = [
        ("AccountId", "account"),
        ("CallId", "call"),
        ("Direction", "outbound"),
        ("From", "07012345678"),
        ("To", "01012345678"),
    ];
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    let sign_text = format!(
        "{origin}{path}AccountIdaccountCallIdcallDirectionoutboundFrom07012345678To01012345678"
    );
    let secret = b"webhook";
    let sig = STANDARD.encode(signed(secret, sign_text.as_bytes()));
    let xml = journal
        .webhook(secret, origin, &path, body.as_bytes(), &sig, 101)
        .await
        .unwrap()
        .unwrap();
    let token = xml
        .split("/media/")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let format = json!({"encoding":"audio/x-mulaw","sampleRate":8000,"channels":1});
    journal
        .claim("call", token, "account", &["inbound".into()], &format, 102)
        .await
        .unwrap();
    assert!(
        journal
            .claim("call", token, "account", &["inbound".into()], &format, 102)
            .await
            .is_err()
    );
    journal
        .observe(&operation, "call", "completed", Some(10))
        .await
        .unwrap();
    let signing = b"01234567890123456789012345678901";
    let evidence = Evidence::new(&journal, "issuer", signing).await.unwrap();
    let payload=json!({"issuer":"issuer","account":"account","call":"call","status":"confirmed","revision":1,"issued":100,"expires":120,"reference":"ref"}).to_string();
    let signature = hex(&signed(signing, payload.as_bytes()));
    assert_eq!(
        evidence
            .accept(&operation, payload.as_bytes(), &signature, 103)
            .await
            .unwrap(),
        "confirmed"
    );
    assert_eq!(
        evidence
            .accept(&operation, payload.as_bytes(), &signature, 103)
            .await
            .unwrap(),
        "confirmed"
    );
    assert_eq!(evidence.status(&operation, 121).await.unwrap(), "redacted");
    assert!(
        evidence
            .accept(&operation, payload.as_bytes(), &signature, 121)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn kat_dial_is_allowlisted_and_reserved_before_network() {
    use axum::{
        Json, Router,
        extract::Path,
        http::StatusCode,
        routing::{get, post},
    };
    use intelligence_voice::carrier::Kat;
    async fn dial(Json(body): Json<serde_json::Value>) -> (StatusCode, Json<serde_json::Value>) {
        assert_eq!(body["Record"], false);
        assert_eq!(body["From"], "07012345678");
        assert_eq!(body["To"], "01012345678");
        (
            StatusCode::CREATED,
            Json(
                json!({"callId":"call","accountId":"account","from":"07012345678","to":"01012345678","direction":"outbound","recording":false,"status":"queued"}),
            ),
        )
    }
    async fn status(Path(id): Path<String>) -> Json<serde_json::Value> {
        Json(
            json!({"callId":id,"accountId":"account","from":"07012345678","to":"01012345678","direction":"outbound","recording":false,"status":"ringing"}),
        )
    }
    async fn hangup(Path(id): Path<String>) -> Json<serde_json::Value> {
        Json(json!({"callId":id,"status":"completed"}))
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v1/accounts/account/calls", post(dial))
                .route("/v1/accounts/account/calls/{id}", get(status).post(hangup)),
        )
        .await
        .unwrap()
    });
    let secret = b"01234567890123456789012345678901";
    let journal = Journal::open(
        sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap(),
        "account",
        "07012345678",
    )
    .await
    .unwrap();
    let carrier = Kat::new(
        "account",
        "07012345678",
        "token",
        secret,
        &format!("http://{addr}"),
        &["01012345678".into()],
    )
    .unwrap();
    assert!(
        carrier
            .dial(&journal, "key", "01099999999", "https://callback.test", 100)
            .await
            .is_err()
    );
    let value = carrier
        .dial(
            &journal,
            "key",
            "+821012345678",
            "https://callback.test",
            100,
        )
        .await
        .unwrap();
    let handle = value["id"].as_str().unwrap();
    assert_eq!(carrier.status(handle).await.unwrap()["status"], "ringing");
    assert!(carrier.status("kat.call.invalid").await.is_err());
    assert_eq!(carrier.cancel(handle).await.unwrap()["status"], "completed");
    assert!(
        carrier
            .dial(&journal, "key", "01012345678", "https://callback.test", 100)
            .await
            .is_err()
    );
    server.abort();
}

#[tokio::test]
async fn telnyx_optional_provider_uses_signed_handle_and_idempotent_commands() {
    use axum::{
        Json, Router,
        extract::Path,
        routing::{get, post},
    };
    use intelligence_voice::carrier::Telnyx;
    async fn dial(Json(body): Json<serde_json::Value>) -> Json<serde_json::Value> {
        assert_eq!(body["retry_on_timeout"], false);
        assert!(body["command_id"].as_str().is_some());
        Json(json!({"data":{"call_control_id":"control+1"}}))
    }
    async fn status(Path(id): Path<String>) -> Json<serde_json::Value> {
        assert_eq!(id, "control+1");
        Json(json!({"data":{"is_alive":true}}))
    }
    async fn hangup(
        Path(id): Path<String>,
        Json(body): Json<serde_json::Value>,
    ) -> Json<serde_json::Value> {
        assert_eq!(id, "control+1");
        assert!(body["command_id"].as_str().is_some());
        Json(json!({"data":{"result":"ok"}}))
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v2/calls", post(dial))
                .route("/v2/calls/{id}", get(status))
                .route("/v2/calls/{id}/actions/hangup", post(hangup)),
        )
        .await
        .unwrap()
    });
    let carrier = Telnyx::new(
        &format!("http://{addr}"),
        "token",
        b"01234567890123456789012345678901",
        "+12025550000",
        "conn",
        &["+12025550123".into()],
    )
    .unwrap();
    assert!(carrier.dial("key", "+12025550124").await.is_err());
    let result = carrier.dial("key", "+12025550123").await.unwrap();
    let handle = result["id"].as_str().unwrap();
    assert_eq!(carrier.status(handle).await.unwrap()["is_alive"], true);
    assert!(carrier.status("control+1.invalid").await.is_err());
    assert_eq!(
        carrier.cancel(handle, "key").await.unwrap()["state"],
        "hangup-requested"
    );
    server.abort();
}

#[tokio::test]
async fn voice_bridge_binary_loads_operator_settings_and_accepts_signed_callback() {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let dir = std::env::temp_dir().join(format!("voice-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let dbfile = dir.join("calls.sqlite");
    let config = dir.join("config.json");
    let opts = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&dbfile)
        .create_if_missing(true);
    let db = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .unwrap();
    let journal = Journal::open(db.clone(), "account", "07012345678")
        .await
        .unwrap();
    let operation = "c".repeat(64);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    journal
        .reserve(&operation, "01012345678", now)
        .await
        .unwrap();
    db.close().await;
    std::fs::write(&config,json!({"call_store":dbfile,"account_id":"account","from":"07012345678","webhook_secret":"webhook","handle_secret":"k".repeat(32),"callback_origin":"https://example.test"}).to_string()).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_voice-bridge"))
        .env("INTELLIGENCE_VOICE_CONFIG", &config)
        .env("CLOUDFLARE_ACCOUNT_ID", "a".repeat(32))
        .env("AI_GATEWAY_TOKEN", "testtoken")
        .env("INTELLIGENCE_VOICE_INSTRUCTIONS", "fixture")
        .env("INTELLIGENCE_VOICE_BIND", format!("127.0.0.1:{port}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let client = reqwest::Client::new();
    let path = format!("/voice/{operation}");
    let body = "AccountId=account&CallId=call&Direction=outbound&From=07012345678&To=01012345678";
    let signature=STANDARD.encode(signed(b"webhook",format!("https://example.test{path}AccountIdaccountCallIdcallDirectionoutboundFrom07012345678To01012345678").as_bytes()));
    let deadline = Instant::now() + Duration::from_secs(5);
    let response = loop {
        match client
            .post(format!("http://127.0.0.1:{port}{path}"))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Signature", &signature)
            .body(body)
            .send()
            .await
        {
            Ok(response) => break response,
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await
            }
            Err(error) => panic!("bridge unavailable {error}"),
        }
    };
    assert_eq!(response.status(), 200);
    assert!(
        response
            .text()
            .await
            .unwrap()
            .contains("wss://example.test/media/")
    );
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
