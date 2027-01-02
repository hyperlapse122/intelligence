use anyhow::Result;
use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use intelligence_integrations::{
    execute,
    oauth::{begin, endpoint},
    policy::{Policy, Review},
};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

struct Request {
    method: Method,
    path: String,
    headers: HeaderMap,
    body: Bytes,
}
fn signer() -> intelligence_operator::Signer {
    intelligence_operator::Signer::new("test", "local", "k1", &"A".repeat(43), &"A".repeat(43))
        .unwrap()
}

#[derive(Clone, Default)]
struct Mock {
    origin: String,
    calls: Arc<Mutex<Vec<Request>>>,
    responses: Arc<Mutex<VecDeque<(u16, V)>>>,
}
impl Mock {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock = Self {
            origin: format!("http://{}", listener.local_addr().unwrap()),
            ..Self::default()
        };
        let state = mock.clone();
        let server = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let state = state.clone();
                async move {
                    state.calls.lock().unwrap().push(Request {
                        method,
                        path: uri.to_string(),
                        headers,
                        body,
                    });
                    let (code, data) = state
                        .responses
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or((500, V::Null));
                    (
                        StatusCode::from_u16(code).unwrap(),
                        [("location", "/redirect")],
                        Json(data),
                    )
                }
            },
        );
        tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        mock
    }
    fn send(&self, status: u16, data: V) {
        self.responses.lock().unwrap().push_back((status, data))
    }
    fn count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
    fn body(&self, n: usize) -> V {
        serde_json::from_slice(&self.calls.lock().unwrap()[n].body).unwrap()
    }
    fn policy(&self) -> V {
        let b = &self.origin;
        json!({"tools":["find"],"url":format!("{b}/mcp"),"oauth":{"issuer":format!("{b}/issuer"),"authorization_endpoint":format!("{b}/authorize"),"token_endpoint":format!("{b}/token"),"resource_metadata_url":format!("{b}/resource"),"authorization_metadata_url":format!("{b}/metadata"),"redirect_uri":format!("{b}/callback"),"client_id":"fixture","scope":"tools"}})
    }
    fn metadata(&self, p: &V, method: &str) {
        let o = &p["oauth"];
        self.send(
            200,
            json!({"resource":p["url"],"authorization_servers":[o["issuer"]]}),
        );
        self.send(200,json!({"issuer":o["issuer"],"authorization_endpoint":o["authorization_endpoint"],"token_endpoint":o["token_endpoint"],"code_challenge_methods_supported":[method],"authorization_response_iss_parameter_supported":true}));
    }
}
async fn run(cfg: &V, name: &str, args: &V) -> Result<V> {
    Ok(serde_json::from_str(
        &execute(cfg, name, args, "operation").await?,
    )?)
}
#[tokio::test]
async fn phone_handles_are_scoped_and_purpose_stays_private() -> Result<()> {
    let m = Mock::start().await;
    let mut cfg = json!({"kat":{"origin":m.origin,"token":"local","handle_secret":"k".repeat(32),"account_id":"ACdemo","from":"+827000000000","destinations":["01000000000"]},"telnyx":{"origin":m.origin,"token":"local","handle_secret":"x".repeat(32),"from":"+12025550101","connection_id":"app","destinations":["+12025550100"]}});
    let record = json!({"callId":"CA123","accountId":"ACdemo","direction":"outbound","from":"07000000000","to":"01000000000","status":"queued","recording":false});
    let args = json!({"to":"+821000000000","purpose":"private"});
    m.send(201, record.clone());
    m.send(200, record.clone());
    m.send(200, json!({"callId":"CA123","status":"completed"}));
    let call = run(&cfg, "phone_call", &args).await?;
    assert_eq!(call["state"], "queued");
    let handle = json!({"id":call["id"]});
    assert_eq!(run(&cfg, "phone_status", &handle).await?["is_alive"], true);
    assert_eq!(run(&cfg, "phone_cancel", &handle).await?["is_alive"], false);
    assert_eq!(
        m.body(0),
        json!({"From":"07000000000","To":"01000000000","Timeout":30,"Record":false})
    );
    assert_eq!(m.body(2), json!({"Status":"completed"}));
    cfg["kat"]["agent_id"] = json!("agent1");
    cfg["kat"]["send_purpose"] = json!(true);
    m.send(409, json!({}));
    m.send(201, record.clone());
    let mut recorded = record;
    recorded["recording"] = json!(true);
    m.send(201, recorded);
    assert!(run(&cfg, "phone_call", &args).await.is_err());
    run(&cfg, "phone_call", &args).await?;
    assert_eq!(m.body(3)["CallContext"]["Instruction"], "private");
    assert!(run(&cfg, "phone_call", &args).await.is_err());
    cfg["kat"]["voice_url"] = json!("https://example.invalid");
    assert!(run(&cfg, "phone_call", &args).await.is_err());
    cfg["phone_provider"] = json!("telnyx");
    assert!(run(&cfg, "phone_cancel", &handle).await.is_err());
    assert!(run(&cfg, "phone_call", &args).await.is_err());
    m.send(200, json!({"data":{"call_control_id":"v3:a/b"}}));
    m.send(200, json!({"data":{"is_alive":true}}));
    m.send(200, json!({"data":{"result":"ok"}}));
    let call = run(
        &cfg,
        "phone_call",
        &json!({"to":"+12025550100","purpose":"private"}),
    )
    .await?;
    let handle = json!({"id":call["id"]});
    assert_eq!(run(&cfg, "phone_status", &handle).await?["is_alive"], true);
    assert_eq!(
        run(&cfg, "phone_cancel", &handle).await?["state"],
        "hangup-requested"
    );
    cfg["telnyx"]["handle_secret"] = json!("y".repeat(32));
    assert!(run(&cfg, "phone_cancel", &handle).await.is_err());
    let calls = m.calls.lock().unwrap();
    assert_eq!(calls.len(), 9);
    assert_eq!(
        calls[3].headers["idempotency-key"],
        calls[4].headers["idempotency-key"]
    );
    assert_eq!(calls[0].headers["idempotency-key"].len(), 66);
    assert_eq!(calls[6].headers["authorization"], "Bearer local");
    assert!(!String::from_utf8_lossy(&calls[6].body).contains("private"));
    assert_eq!(calls[7].path, "/v2/calls/v3%3Aa%2Fb");
    assert_eq!(calls[8].path, "/v2/calls/v3%3Aa%2Fb/actions/hangup");
    Ok(())
}
#[tokio::test]
async fn device_lease_and_outcome_are_bound() -> Result<()> {
    let m = Mock::start().await;
    let expiry = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64 + 10000;
    let mut cfg = json!({"devices":{"tablet":{"origin":m.origin,"token":"local","session_id":"paired","expires_at_ms":expiry,"actions":{"open":{"action":{"kind":"launch"},"postcondition":{"kind":"foreground-package"}}}}}});
    let args = json!({"device":"tablet","action":"open"});
    let mut result = json!({"sessionId":"paired","operationId":"operation","state":"verified","observationId":"fresh"});
    m.send(200, result.clone());
    result["sessionId"] = json!("other");
    m.send(200, result);
    assert_eq!(
        run(&cfg, "device_action", &args).await?,
        json!({"state":"verified"})
    );
    assert_eq!(m.body(0)["deadlineAt"], expiry);
    assert!(run(&cfg, "device_action", &args).await.is_err());
    cfg["devices"]["tablet"]["expires_at_ms"] = json!(0);
    assert!(run(&cfg, "device_action", &args).await.is_err());
    assert_eq!(m.count(), 2);
    Ok(())
}
#[tokio::test]
async fn public_issue_creation_scans_closed_pages_and_fails_closed() -> Result<()> {
    let m = Mock::start().await;
    let cfg = json!({"github":{"origin":m.origin,"token":"local","repository":"test/project"}});
    let args = json!({"title":"export files","body":"unsupported format"});
    m.send(200, json!([]));
    m.send(201, json!({"number":4}));
    m.send(200, json!(vec![json!({"pull_request":{}}); 100]));
    m.send(
        200,
        json!([{"number":4,"title":"Export file","body":null,"state":"closed"}]),
    );
    assert_eq!(
        run(&cfg, "github_issue", &args).await?,
        json!({"created":true,"url":"https://github.com/test/project/issues/4"})
    );
    assert_eq!(
        m.body(1)["body"],
        "Agent capability: export files\n\nunsupported format"
    );
    assert_eq!(run(&cfg, "github_issue", &args).await?["created"], false);
    assert!(
        run(
            &cfg,
            "github_issue",
            &json!({"title":"export files","body":"private"})
        )
        .await
        .is_err()
    );
    m.send(
        200,
        json!(vec![
            json!({"title":"other","body":"Agent capability: other","state":"open"});
            5
        ]),
    );
    m.send(307, json!({}));
    m.send(200, json!([{}]));
    for _ in 0..3 {
        assert!(run(&cfg, "github_issue", &args).await.is_err());
    }
    let calls = m.calls.lock().unwrap();
    assert_eq!(calls.len(), 7);
    assert!(calls[3].path.ends_with("&page=2"));
    assert!(calls[4..].iter().all(|c| c.method == Method::GET));
    Ok(())
}
#[tokio::test]
async fn pkce_is_single_use_bound_to_resource_and_credential() -> Result<()> {
    let m = Mock::start().await;
    let p = m.policy();
    let base = &m.origin;
    m.metadata(&p, "S256");
    let mut grant = begin(&p).await?;
    let params: HashMap<_, _> = grant.url.query_pairs().into_owned().collect();
    assert_eq!(params["resource"], format!("{base}/mcp"));
    assert!(!params.contains_key("code_verifier"));
    let callback = format!(
        "{base}/callback?state={}&iss={base}/issuer&code=fixture",
        params["state"]
    );
    for bad in [
        callback.replace(&params["state"], "wrong"),
        callback.replace("/issuer", "/other"),
        format!("{callback}&code=duplicate"),
        callback.replace("/callback", "/other"),
    ] {
        assert!(grant.complete(&bad).await.is_err());
    }
    assert_eq!(m.count(), 2);
    let response = json!({"access_token":"fixture-secret","expires_in":300,"token_type":"Bearer"});
    m.send(200, response.clone());
    let token = grant.complete(&callback).await?;
    assert!(grant.complete(&callback).await.is_err());
    let form: HashMap<_, _> = url::form_urlencoded::parse(&m.calls.lock().unwrap()[2].body)
        .into_owned()
        .collect();
    assert_eq!(form["resource"], params["resource"]);
    assert_eq!(form["code"], "fixture");
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"])),
        params["code_challenge"]
    );
    assert_eq!(token.authorization_header(&p)?, "Bearer fixture-secret");
    let mut other = p.clone();
    other["url"] = json!(format!("{base}/different"));
    assert!(token.authorization_header(&other).is_err());
    let cfg = json!({"tenant":"test","mcp":{"fixture":p}});
    let reviewed = json!({"run":{"status":"Approval","pending":[{"name":"mcp_list","args":{"server":"fixture"}}]}});
    let policy = Policy::new("test", &[42; 32], || {
        Ok(json!({"tenant":"test","version":"v1","grants":{"operator":{"mcp_list":30}}}))
    })?;
    let r = Review {
        principal: "operator",
        endpoint: base,
        run_id: "run",
        reviewed: &reviewed,
        config: &cfg,
        credentials: &[("fixture", &token)],
    };
    let approval = policy.issue(&r).await?;
    assert!(!approval.to_string().contains("fixture-secret"));

    let (effective, call) = policy.verify(&approval, &r).await?;
    assert_eq!(effective, cfg);
    m.send(200,json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}}));
    m.send(202, V::Null);
    m.send(
        200,
        json!({"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"find"}]}}),
    );
    let output = intelligence_tools::extensions::execute_with_oauth(
        &effective,
        "mcp_list",
        &call["args"],
        "key",
        |server| token.authorization_header(server),
    )
    .await?;
    assert_eq!(output, r#"[{"name":"find"}]"#);
    assert!(
        m.calls.lock().unwrap()[3..].iter().all(
            |req| req.path == "/mcp" && req.headers["authorization"] == "Bearer fixture-secret"
        )
    );

    m.metadata(&p, "S256");
    let mut next = begin(&p).await?;
    let state = next
        .url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    m.send(200, response);
    let replacement = next
        .complete(&callback.replace(&params["state"], &state))
        .await?;
    assert!(
        policy
            .verify(
                &approval,
                &Review {
                    credentials: &[("fixture", &replacement)],
                    ..r
                }
            )
            .await
            .is_err()
    );
    Ok(())
}
#[tokio::test]
async fn oauth_rejects_metadata_mismatch_redirects_and_wrong_audience() -> Result<()> {
    for raw in [
        "http://localhost",
        "http://127.1",
        "https://@example.org",
        "https://example.org/#",
        "https://a\\b",
    ] {
        assert!(endpoint(raw, true).is_err());
    }
    let m = Mock::start().await;
    let p = m.policy();
    m.send(200, json!({"resource":"wrong"}));
    assert!(begin(&p).await.is_err());
    m.metadata(&p, "plain");
    assert!(begin(&p).await.is_err());
    for (code, data) in [
        (307, json!({})),
        (
            200,
            json!({"access_token":"token","expires_in":300,"token_type":"Bearer","resource":"other"}),
        ),
    ] {
        m.metadata(&p, "S256");
        let mut auth = begin(&p).await?;
        let state = auth
            .url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let callback = format!(
            "{}/callback?state={state}&iss={}/issuer&code=test",
            m.origin, m.origin
        );
        m.send(code, data);
        assert!(auth.complete(&callback).await.is_err());
        assert!(auth.complete(&callback).await.is_err());
    }
    assert_eq!(m.count(), 9);
    Ok(())
}
#[tokio::test]
async fn ambiguous_dial_is_reserved_until_signed_callback() -> Result<()> {
    use hmac::{Hmac, Mac};
    let m = Mock::start().await;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("calls.db");
    let origin = "https://voice.example.invalid";
    let cfg = json!({"kat":{"origin":m.origin,"token":"local","handle_secret":"k".repeat(32),"account_id":"ACdemo","from":"+827000000000","destinations":["01000000000"],"call_store":file,"webhook_secret":"test","callback_origin":origin}});
    let args = json!({"to":"01000000000","purpose":"approved"});
    m.send(503, json!({}));
    assert!(run(&cfg, "phone_call", &args).await.is_err());
    let body = m.body(0);
    let url = body["StatusCallback"].as_str().unwrap();
    let db =
        sqlx::SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&file))
            .await?;
    let journal = intelligence_voice::journal::Journal::open(db.clone(), "ACdemo", "07000000000")
        .await
        .unwrap();
    let fields = [
        ("AccountId", "ACdemo"),
        ("CallId", "CA123"),
        ("CallStatus", "no-answer"),
        ("Direction", "outbound"),
        ("From", "07000000000"),
        ("Timestamp", "2027-01-01T00:00:00Z"),
        ("To", "01000000000"),
    ];
    let mut mac = Hmac::<Sha256>::new_from_slice(b"test")?;
    mac.update(url.as_bytes());
    for (k, v) in fields {
        mac.update(k.as_bytes());
        mac.update(v.as_bytes());
    }
    let sig = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    let payload = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    journal
        .webhook(
            b"test",
            origin,
            url.strip_prefix(origin).unwrap(),
            payload.as_bytes(),
            &sig,
            1798761600,
        )
        .await
        .unwrap();
    let result = intelligence_integrations::recover_kat(&cfg["kat"], "operation")
        .await?
        .unwrap();
    assert_eq!(result["state"], "no-answer");
    assert_eq!(result["is_alive"], false);

    assert!(run(&cfg, "phone_call", &args).await.is_err());
    assert_eq!(m.count(), 1);
    Ok(())
}

#[tokio::test]
async fn revoked_claim_never_dispatches_and_only_independent_findings_can_replay() -> Result<()> {
    use intelligence_operator::{Runner, receipts::Journal};
    use std::cell::Cell;
    let m = Mock::start().await;
    let runner = Runner::new(&m.origin, signer(), "demo", "default")?;
    let db = sqlx::SqlitePool::connect("sqlite::memory:").await?;
    let journal = Journal::open(db.clone()).await?;
    let live = Cell::new(true);
    let policy = Policy::new("test_demo", &[42; 32], || {
        let mut rules = json!({"tenant":"test_demo","version":"1","grants":{"sam":{"github_issue":30,"reconcile:github_issue":30},"pat":{"reconcile:github_issue":30}}});
        if m.count() >= 2 {
            rules["grants"]["sam"]
                .as_object_mut()
                .unwrap()
                .remove("github_issue");
        }
        if !live.get() {
            rules["grants"]["pat"] = json!({});
        }
        Ok(rules)
    })?;
    let cfg = json!({"tenant":"test_demo","github":{"origin":m.origin,"repository":"test/project","token":"local"}});
    let call =
        json!({"name":"github_issue","args":{"title":"export files","body":"unsupported format"}});
    let view = json!({"version":8,"run":{"status":"Approval","pending":[call]}});
    let claim = json!({"version":9,"run":{"status":"External","pending":[call]}});
    let review = Review {
        principal: "sam",
        endpoint: &m.origin,
        run_id: "r",
        reviewed: &view,
        config: &cfg,
        credentials: &[],
    };
    let approval = policy.issue(&review).await?;
    m.send(200, view.clone());
    m.send(200, claim.clone());
    assert!(
        journal
            .execute(&runner, &policy, &review, &approval)
            .await
            .is_err()
    );
    assert_eq!(m.count(), 2);
    let row: (String, String, String, Option<String>) = sqlx::query_as(
        "SELECT tenant,principal,tool,output FROM operator_approvals JOIN receipts USING(key)",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(
        row,
        (
            "test_demo".into(),
            "sam".into(),
            "github_issue".into(),
            None
        )
    );
    m.send(200, claim.clone());
    assert!(
        journal
            .recover(&runner, &policy, "sam", "r", &claim, Some("self"))
            .await
            .is_err()
    );
    m.send(200, claim.clone());
    m.send(503, json!({}));
    assert!(
        journal
            .recover(&runner, &policy, "pat", "r", &claim, Some("verified"))
            .await
            .is_err()
    );
    m.send(200, claim.clone());
    assert!(
        journal
            .recover(&runner, &policy, "pat", "r", &claim, Some("replace"))
            .await
            .is_err()
    );
    m.send(200, claim.clone());
    m.send(200, json!({"version":10,"run":{"status":"Ready"}}));
    journal
        .recover(&runner, &policy, "pat", "r", &claim, None)
        .await?;
    assert_eq!(m.calls.lock().unwrap().last().unwrap().body, "verified");
    live.set(false);
    m.send(200, claim.clone());
    assert!(
        journal
            .recover(&runner, &policy, "pat", "r", &claim, None)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn schedule_revocation_between_model_steps_stops_before_second_request() -> Result<()> {
    use intelligence_operator::{
        Runner,
        schedules::{Schedule, Terms},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let runner = Runner::new(
        &format!("http://{}", listener.local_addr()?),
        signer(),
        "demo",
        "default",
    )?;
    let db = sqlx::SqlitePool::connect("sqlite::memory:").await?;
    let schedule = Arc::new(Schedule::open(db.clone(), &runner, "owner").await?);
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    schedule
        .propose(&Terms {
            id: "daily".into(),
            goal: "report".into(),
            interval: 30,
            due: now,
            expires: now + 100,
        })
        .await?;
    let review = schedule.review("daily").await?;
    assert!(
        Schedule::open(db, &runner, "other")
            .await?
            .decide(&review, true)
            .await
            .is_err()
    );
    schedule.decide(&review, true).await?;
    let mut changed = runner.clone();
    changed.route = "changed".into();
    assert!(schedule.tick(&changed).await.is_err());
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let owner = schedule.clone();
    let app=Router::new().fallback(move ||{
 let owner=owner.clone();let count=count.clone();async move{
 count.fetch_add(1,Ordering::SeqCst);
 owner.decide(&owner.review("daily").await.unwrap(),false).await.unwrap();
 Json(json!({"version":0,"run":{"status":"Ready","pending":[],"messages":[{},{"content":"report"}]}}))
 }});
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert!(
        schedule
            .tick(&runner)
            .await
            .unwrap_err()
            .to_string()
            .contains("revoked")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(schedule.tick(&runner).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_deleted_run_ends_its_scheduled_occurrence() -> Result<()> {
    use intelligence_operator::{
        Runner,
        schedules::{Schedule, Terms},
    };
    let mock = Mock::start().await;
    let runner = Runner::new(&mock.origin, signer(), "demo", "default")?;
    let db = sqlx::SqlitePool::connect("sqlite::memory:").await?;
    let schedule = Schedule::open(db, &runner, "owner").await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    schedule
        .propose(&Terms {
            id: "daily".into(),
            goal: "report".into(),
            interval: 3600,
            due: now,
            expires: now + 100,
        })
        .await?;
    schedule
        .decide(&schedule.review("daily").await?, true)
        .await?;
    mock.send(410, V::Null);
    assert!(schedule.tick(&runner).await?.is_empty());
    assert!(schedule.tick(&runner).await?.is_empty());
    assert_eq!(mock.count(), 1);
    Ok(())
}

#[tokio::test]
async fn approved_local_tools_record_results_before_delivery() -> Result<()> {
    use intelligence_operator::{Runner, receipts::Journal};
    let root = tempfile::tempdir()?;
    let m = Mock::start().await;
    let runner = Runner::new(&m.origin, signer(), "demo", "default")?;
    let db = sqlx::SqlitePool::connect("sqlite::memory:").await?;
    let journal = Journal::open(db.clone()).await?;
    let policy = Policy::new("test_demo", &[42; 32], || {
        Ok(
            json!({"tenant":"test_demo","version":"1","grants":{"sam":{"file_list":30,"skill_propose":30}}}),
        )
    })?;
    let cfg = json!({"tenant":"test_demo","files":root.path().join("files.db"),"file_paths":["notes"],"learning":{"directory":root.path().join("skills")}});
    for (name, args) in [
        ("file_list", json!({})),
        (
            "skill_propose",
            json!({"name":"guide","content":"Review the totals."}),
        ),
    ] {
        let call = json!({"id":"a","name":name,"args":args});
        let view = json!({"version":1,"run":{"status":"Approval","pending":[call]}});
        let review = Review {
            principal: "sam",
            endpoint: &m.origin,
            run_id: name,
            reviewed: &view,
            config: &cfg,
            credentials: &[],
        };
        let approval = policy.issue(&review).await?;
        m.send(200, view.clone());
        m.send(
            200,
            json!({"version":2,"run":{"status":"External","pending":[call]}}),
        );
        m.send(503, json!({}));
        assert!(
            journal
                .execute(&runner, &policy, &review, &approval)
                .await
                .is_err()
        );
        let output: String = sqlx::query_scalar("SELECT output FROM receipts WHERE run_id=?")
            .bind(name)
            .fetch_one(&db)
            .await?;
        let value: V = serde_json::from_str(&output)?;
        if name == "file_list" {
            assert_eq!(value, json!([{"path":"notes","revision":"0"}]));
        } else {
            assert!(value["proposal"].is_string());
        }
    }
    assert_eq!(m.count(), 6);
    Ok(())
}
