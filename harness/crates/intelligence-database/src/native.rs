//! Versioned database initialization on the caller's existing SQLx pool.
#[cfg(feature = "postgres")]
use crate::entities;
use crate::migration::{self, Database, Migrator};
#[cfg(feature = "postgres")]
use sea_orm::EntityTrait;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, DbErr, TransactionTrait};
use sea_orm_migration::MigratorTrait;
use sea_orm_migration::SchemaManager;

async fn apply<D: Database>(db: DatabaseConnection, tenant: Option<&str>) -> Result<(), DbErr> {
    let tx = db.begin().await?;
    // A pooled reader can inspect the schema as soon as this call returns.
    // Wait for rollback on failure instead of queueing it from Drop.
    let result = async {
        if db.get_database_backend() == DbBackend::Postgres {
            tx.execute_unprepared("SELECT pg_advisory_xact_lock(713215934)")
                .await?;
        } else {
            Migrator::<D>::install(&tx).await?;
            tx.execute_unprepared("UPDATE seaql_migrations SET version=version WHERE 0")
                .await?;
        }
        Migrator::<D>::up(&tx, None).await?;
        migration::validate(D::TARGET, &SchemaManager::new(&tx)).await?;
        #[cfg(feature = "postgres")]
        if let Some(tenant) = tenant {
            use entities::work::owner;
            use sea_orm::{ActiveModelTrait, Set};
            if tenant.is_empty() {
                return Err(DbErr::Migration("Missing tenant".into()));
            }
            match owner::Entity::find_by_id(1).one(&tx).await? {
                Some(row) if row.tenant != tenant => {
                    return Err(DbErr::Migration(
                        "Job database belongs to another tenant".into(),
                    ));
                }
                Some(_) => {}
                None => {
                    owner::ActiveModel {
                        id: Set(1),
                        tenant: Set(tenant.into()),
                    }
                    .insert(&tx)
                    .await?;
                }
            }
        }
        #[cfg(not(feature = "postgres"))]
        debug_assert!(tenant.is_none());
        Ok(())
    }
    .await;
    if let Err(error) = result {
        tx.rollback().await?;
        return Err(error);
    }
    tx.commit().await
}
fn error(e: DbErr) -> sqlx::Error {
    sqlx::Error::Protocol(e.to_string())
}
#[cfg(feature = "sqlite")]
pub fn sqlite_connection(pool: &sqlx::SqlitePool) -> DatabaseConnection {
    sea_orm::SqlxSqliteConnector::from_sqlx_sqlite_pool(pool.clone())
}
#[cfg(feature = "sqlite")]
pub async fn sqlite(pool: &sqlx::SqlitePool) -> Result<(), sqlx::Error> {
    apply::<migration::Local>(sqlite_connection(pool), None)
        .await
        .map_err(error)
}
#[cfg(feature = "postgres")]
pub fn postgres_connection(pool: &sqlx::PgPool) -> DatabaseConnection {
    sea_orm::SqlxPostgresConnector::from_sqlx_postgres_pool(pool.clone())
}
#[cfg(feature = "postgres")]
pub async fn jobs(pool: &sqlx::PgPool, tenant: &str) -> Result<(), sqlx::Error> {
    apply::<migration::Jobs>(postgres_connection(pool), Some(tenant))
        .await
        .map_err(error)
}
#[cfg(feature = "postgres")]
pub async fn job_tables(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    apply::<migration::Jobs>(postgres_connection(pool), None)
        .await
        .map_err(error)
}
#[cfg(feature = "postgres")]
pub async fn native(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    apply::<migration::Service>(postgres_connection(pool), None)
        .await
        .map_err(error)
}
#[cfg(feature = "postgres")]
pub async fn prepare_job_schema(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    let tx = postgres_connection(pool).begin().await.map_err(error)?;
    tx.execute_unprepared("SELECT pg_advisory_xact_lock(84691,2)")
        .await
        .map_err(error)?;
    tx.execute_unprepared("CREATE SCHEMA IF NOT EXISTS agent_jobs")
        .await
        .map_err(error)?;
    tx.commit().await.map_err(error)
}
