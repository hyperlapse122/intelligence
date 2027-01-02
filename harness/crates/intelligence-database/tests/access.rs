//! The registry rules that do not need a running host. Both hosts run the whole sign-in suite.
#![cfg(all(feature = "d1", feature = "sqlite"))]
use harness_protocol::{Call, Claims, SigningKey, sign};
use intelligence_database::{
    access::{Access, Denied, Registry},
    orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement},
};

const NOW: u64 = 1_800_000_000;
/// The public key that belongs to the private key of 32 zero bytes.
const PUBLIC_KEY: &str = "O2onvM62pC1io6jQKm8Nc2UyFXcd4kOmOsBIoYtZ2ik";
const CALL: Call = Call {
    method: "GET",
    path: "/runs/one",
    version: None,
    body: b"",
};

fn token(app: &str, request: &str, issued: u64) -> String {
    let claims = Claims {
        app: app.into(),
        environment: "test".into(),
        space: "alice".into(),
        routes: ["default".into(), "private".into()].into(),
        method: CALL.method.into(),
        path: CALL.path.into(),
        body_sha256: CALL.body_sha256(),
        version: None,
        request: request.into(),
        issued,
        expires: issued + 300,
    };
    let key = SigningKey::from_bytes(&[0; 32]);
    format!("Bearer {}", sign(&key, "k1", &claims))
}

async fn database() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for (_, sql) in intelligence_database::d1_migrations() {
        db.execute_unprepared(&sql).await.unwrap();
    }
    for app in ["notes", "tasks"] {
        db.execute_unprepared(&format!(
            r#"INSERT INTO apps (id, routes) VALUES ('{app}', '["default","plain"]');
               INSERT INTO app_keys (app, id, public_key) VALUES ('{app}', 'k1', '{PUBLIC_KEY}');"#
        ))
        .await
        .unwrap();
    }
    db
}

async fn admit(db: &DatabaseConnection, token: &str, now: u64) -> Result<Access, Denied> {
    let registry = Registry {
        db,
        environment: "test",
    };
    registry.admit(token, None, &CALL, now).await
}

async fn used(db: &DatabaseConnection) -> i64 {
    let count = Statement::from_string(DbBackend::Sqlite, "SELECT count(*) AS n FROM app_requests");
    let row = db.query_one(count).await.unwrap().unwrap();
    row.try_get("", "n").unwrap()
}

#[tokio::test]
async fn a_request_id_works_once_per_app() {
    let db = database().await;
    let access = admit(&db, &token("notes", "one", NOW), NOW).await.unwrap();
    assert_eq!(access.space(), "notes_alice");
    let replay = admit(&db, &token("notes", "one", NOW + 1), NOW + 1).await;
    assert!(matches!(replay, Err(Denied::Unauthorized)));
    let other = admit(&db, &token("tasks", "one", NOW), NOW).await.unwrap();
    assert_eq!(other.space(), "tasks_alice");
}

#[tokio::test]
async fn a_used_id_is_kept_past_expiry_for_replicas_with_a_slow_clock() {
    let db = database().await;
    admit(&db, &token("notes", "one", NOW), NOW).await.unwrap();
    // The token expires at NOW + 300 and its id goes away 600 seconds later.
    let fast = NOW + 900;
    admit(&db, &token("notes", "two", fast), fast)
        .await
        .unwrap();
    assert!(admit(&db, &token("notes", "one", NOW), NOW).await.is_err());
    assert_eq!(used(&db).await, 2);
    let late = NOW + 901;
    admit(&db, &token("notes", "three", late), late)
        .await
        .unwrap();
    assert_eq!(used(&db).await, 2, "old ids must not pile up");
}

#[tokio::test]
async fn saved_work_stops_with_its_key_and_loses_removed_routes() {
    let db = database().await;
    let registry = Registry {
        db: &db,
        environment: "test",
    };
    let access = admit(&db, &token("notes", "one", NOW), NOW).await.unwrap();
    let routes = |access: &Access| access.caller().routes.iter().cloned().collect::<Vec<_>>();
    // "private" is signed but not registered, "plain" is registered but not signed.
    assert_eq!(routes(&access), ["default"]);
    let saved = serde_json::to_string(access.grant()).unwrap();
    let grant = || serde_json::from_str(&saved).unwrap();
    assert_eq!(
        registry.resume(grant()).await.unwrap().space(),
        "notes_alice"
    );

    db.execute_unprepared(r#"UPDATE apps SET routes = '["plain"]' WHERE id = 'notes'"#)
        .await
        .unwrap();
    assert!(routes(&registry.resume(grant()).await.unwrap()).is_empty());
    db.execute_unprepared("DELETE FROM app_keys WHERE app = 'notes'")
        .await
        .unwrap();
    let removed = registry.resume(grant()).await;
    assert!(matches!(removed, Err(Denied::Unauthorized)));
}
