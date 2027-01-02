use intelligence_jobs::{Budget, BudgetError};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;

#[tokio::test]
async fn concurrent_reservation_and_settlement() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .unwrap();
    let schema = format!("budget_test_{}", std::process::id());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&pool)
        .await
        .unwrap();
    let scoped = PgPoolOptions::new()
        .max_connections(4)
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
    let budget = Budget::new(scoped.clone(), 50, 50).unwrap();
    budget.initialize().await.unwrap();
    let (a, b) = tokio::join!(budget.reserve("a", 0, 1), budget.reserve("b", 0, 1));
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert!(matches!(
        if a.is_err() { a } else { b },
        Err(BudgetError::Exhausted)
    ));
    let winner: String = sqlx::query_scalar("SELECT run FROM charges")
        .fetch_one(&scoped)
        .await
        .unwrap();
    assert!(matches!(
        budget.reserve(&winner, 0, 1).await,
        Err(BudgetError::AlreadyReserved)
    ));
    assert!(budget.settle(&winner, 0, 10).await.unwrap());
    assert!(!budget.settle(&winner, 0, 1).await.unwrap());
    assert!(budget.reserve("next", 0, 1).await.is_err());
    for sql in [
        "CREATE TABLE goals(id TEXT PRIMARY KEY,cap BIGINT,state TEXT)",
        "CREATE TABLE goal_runs(run TEXT PRIMARY KEY,goal TEXT)",
    ] {
        sqlx::query(sql).execute(&scoped).await.unwrap();
    }
    for sql in [
        "INSERT INTO goals VALUES('goal',70,'active')",
        "INSERT INTO goal_runs VALUES('goal1','goal'),('goal2','goal')",
    ] {
        sqlx::query(sql).execute(&scoped).await.unwrap();
    }
    let goal_budget = Budget::new(scoped.clone(), 1000, 50).unwrap();
    goal_budget.reserve("goal1", 0, 2).await.unwrap();
    assert!(matches!(
        goal_budget.reserve("goal2", 0, 2).await,
        Err(BudgetError::GoalLimit)
    ));
    assert!(goal_budget.settle("goal1", 0, 2).await.unwrap());
    goal_budget.reserve("goal2", 0, 2).await.unwrap();
    let rates = |value| serde_json::from_value(value).unwrap();
    let priced = |value| goal_budget.clone().with_rates(rates(value));
    let before = json!({"run":{"usage":[]}});
    let after = json!({"run":{"usage":[{"model":"test","prompt_tokens":22,"completion_tokens":3,
        "cache_read_tokens":10,"cache_write_tokens":10}]}});
    // Without the rate for a cache write the whole reservation stays.
    let partial = priced(json!({"test":{"input":1_000_000,"output":2_000_000}})).unwrap();
    let settled = partial.settle_response("goal2", 0, &before, &after);
    assert!(!settled.await.unwrap());
    let actual = || sqlx::query_scalar("SELECT actual FROM charges WHERE run='goal2'");
    let open: Option<i64> = actual().fetch_one(&scoped).await.unwrap();
    assert_eq!(open, None);
    let full = json!({"test":{"input":1_000_000,"output":2_000_000,"cache_read":100_000,"cache_write":1_500_000}});
    let settled = priced(full)
        .unwrap()
        .settle_response("goal2", 0, &before, &after)
        .await;
    assert!(settled.unwrap());
    let paid: Option<i64> = actual().fetch_one(&scoped).await.unwrap();
    assert_eq!(paid, Some(2 + 1 + 15 + 6));
    let dear = json!({"test":{"input":1,"output":1,"cache_write":1_000_000_001_u64}});
    assert!(matches!(priced(dear), Err(BudgetError::Invalid)));
    scoped.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&pool)
        .await
        .unwrap();
}
