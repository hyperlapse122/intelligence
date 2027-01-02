use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use harness_client::{Client, Signer};
use intelligence_jobs::{Budget, conversations::Conversations};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

type StateMap = Arc<Mutex<HashMap<String, String>>>;
async fn create(
    Path(id): Path<String>,
    State(state): State<StateMap>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut map = state.lock().unwrap();
    if map.contains_key(&id) {
        return (StatusCode::CONFLICT, Json(json!({})));
    }
    let goal = body["goal"].as_str().unwrap().to_string();
    if goal == "expired" {
        return (StatusCode::GONE, Json(json!({})));
    }
    map.insert(id, goal.clone());
    (StatusCode::CREATED, Json(view(&goal)))
}
async fn read(Path(id): Path<String>, State(state): State<StateMap>) -> Json<Value> {
    Json(view(state.lock().unwrap().get(&id).unwrap()))
}
fn view(goal: &str) -> Value {
    json!({"version":1,"run":{"messages":[{},{"content":goal}],"status":{"Completed":"verified"},"route":null}})
}

#[tokio::test]
async fn restart_keeps_order_and_ownership() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let base = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("conversation_test_{}", std::process::id());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&base)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .after_connect({
            let schema = schema.clone();
            move |conn, _| {
                let schema = schema.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path TO {schema}"))
                        .execute(conn)
                        .await?;
                    Ok(())
                })
            }
        })
        .connect(&url)
        .await
        .unwrap();
    let state: StateMap = Default::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/runs/{id}", post(create).get(read))
                .with_state(state.clone()),
        )
        .into_future(),
    );
    let budget = Budget::new(pool.clone(), 1000, 50).unwrap();
    budget.initialize().await.unwrap();
    let queue = Conversations::new(
        pool.clone(),
        budget,
        Client::new(
            harness_client::http().unwrap(),
            Signer::new("test", "local", "k1", &"A".repeat(43), &"A".repeat(43)).unwrap(),
            &format!("http://{address}"),
            "a",
            "default",
        )
        .unwrap(),
    );
    queue.initialize().await.unwrap();
    let first = queue.schedule("chat", "one", "first", 1).await.unwrap();
    assert_eq!(
        first,
        "7f9b6eebca6f9a1228f6399c5cea2637dbe7f759352995a94ed36f500a41e4a2"
    );
    assert_eq!(
        queue.schedule("chat", "one", "first", 1).await.unwrap(),
        first
    );
    assert!(queue.schedule("chat", "one", "changed", 1).await.is_err());
    let second = queue.schedule("chat", "two", "followup", 1).await.unwrap();
    queue.schedule("chat", "withdraw", "skip", 1).await.unwrap();
    queue.withdraw("chat", "withdraw").await.unwrap();
    let (first_wake, second_wake) = tokio::join!(queue.wake(), queue.wake());
    first_wake.unwrap();
    second_wake.unwrap();
    assert_eq!(queue.sessions().await.unwrap(), vec!["chat"]);
    assert!(queue.advance("chat").await.unwrap());
    assert_eq!(queue.sessions().await.unwrap(), vec!["chat"]);
    assert!(queue.advance("chat").await.unwrap());
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT input,answer FROM turns ORDER BY position")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        vec![
            ("first".into(), "verified".into()),
            ("followup".into(), "verified".into())
        ]
    );
    assert!(state.lock().unwrap()[&second].contains(r#"[["first", "verified"]]"#));
    assert!(state.lock().unwrap()[&second].contains("verified"));
    assert!(queue.sessions().await.unwrap().is_empty());
    let history = queue.history("chat", 0, 100, "verified").await.unwrap();
    assert_eq!(history.len(), 2);
    queue
        .reset("chat", history[1]["position"].as_i64().unwrap())
        .await
        .unwrap();
    assert!(queue.history("chat", 0, 100, "").await.unwrap().is_empty());

    for (operation, input) in [("gone", "expired"), ("next", "later")] {
        queue.schedule("late", operation, input, 1).await.unwrap();
    }
    for _ in 0..2 {
        queue.wake().await.unwrap();
        assert!(queue.advance("late").await.unwrap());
    }
    let states: Vec<(String,)> =
        sqlx::query_as("SELECT state FROM turns WHERE session='late' ORDER BY position")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(states, [("expired".into(),), ("completed".into(),)]);
    server.abort();
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&base)
        .await
        .unwrap();
}
