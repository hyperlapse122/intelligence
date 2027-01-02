#![cfg(feature = "sqlite")]
use intelligence_database::sqlite;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
#[tokio::test]
async fn concurrent_initialization_and_unknown_version() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("fresh.db"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let (a, b) = tokio::join!(sqlite(&pool), sqlite(&pool));
    a.unwrap();
    b.unwrap();
    sqlite(&pool).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM seaql_migrations")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    sqlx::query("INSERT INTO seaql_migrations VALUES('future',0)")
        .execute(&pool)
        .await
        .unwrap();
    assert!(sqlite(&pool).await.is_err());
}
#[tokio::test]
async fn existing_table_rolls_back_initialization() {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql("CREATE TABLE turns(unknown TEXT);INSERT INTO turns VALUES('keep')")
        .execute(&pool)
        .await
        .unwrap();
    assert!(sqlite(&pool).await.is_err());
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='table'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(tables, ["turns"]);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT unknown FROM turns")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "keep"
    );
}

#[tokio::test]
async fn shared_models_read_sqlite_rows_without_postgres_ordering_columns() {
    use intelligence_database::entities::work::{conversation_timers, jobs, owner};
    use sea_orm::{EntityTrait, SqlxSqliteConnector};
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlite(&pool).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO owner VALUES(1,'space');
        INSERT INTO jobs(id,terms,state) VALUES('j','{}','ready');
        INSERT INTO conversation_timers VALUES('r','s','op','{}',42,'scheduled');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let db = SqlxSqliteConnector::from_sqlx_sqlite_pool(pool);
    assert_eq!(
        owner::Entity::find_by_id(1)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .tenant,
        "space"
    );
    assert_eq!(
        jobs::Entity::find_by_id("j")
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .acknowledged,
        Some(0)
    );
    assert_eq!(
        conversation_timers::Entity::find_by_id("r")
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .due,
        42
    );
}

#[tokio::test]
async fn reopening_checks_columns_even_when_the_ledger_is_current() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlite(&pool).await.unwrap();
    sqlx::query("ALTER TABLE jobs DROP COLUMN acknowledged")
        .execute(&pool)
        .await
        .unwrap();
    assert!(sqlite(&pool).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM seaql_migrations")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
}
