//! The numbered schema of each physical database.
mod common;
mod m20270101_000001_baseline;
#[cfg(feature = "access")]
mod m20270102_000001_apps;
#[cfg(feature = "access")]
mod m20270103_000001_sealed_runs;
#[cfg(feature = "postgres")]
mod m20270104_000001_plain_memory;
#[cfg(all(feature = "d1", feature = "sqlite"))]
mod m20270104_000002_memory_vectors;
#[cfg(feature = "postgres")]
mod native;
#[cfg(feature = "postgres")]
mod postgres;
#[cfg(feature = "sqlite")]
mod sqlite;

use sea_orm_migration::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// All local stores in one SQLite file.
    #[cfg(feature = "sqlite")]
    Local,
    /// The job database of one space.
    #[cfg(feature = "postgres")]
    Jobs,
    /// The run service.
    #[cfg(feature = "postgres")]
    Service,
    /// The D1 database of the Worker.
    #[cfg(all(feature = "d1", feature = "sqlite"))]
    Cloud,
}

pub(crate) trait Database: Send + Sync + 'static {
    const TARGET: Target;
}
#[cfg(feature = "sqlite")]
pub(crate) struct Local;
#[cfg(feature = "sqlite")]
impl Database for Local {
    const TARGET: Target = Target::Local;
}
#[cfg(feature = "postgres")]
pub(crate) struct Jobs;
#[cfg(feature = "postgres")]
impl Database for Jobs {
    const TARGET: Target = Target::Jobs;
}
#[cfg(feature = "postgres")]
pub(crate) struct Service;
#[cfg(feature = "postgres")]
impl Database for Service {
    const TARGET: Target = Target::Service;
}

pub(crate) struct Migrator<D>(std::marker::PhantomData<D>);
impl<D: Database> MigratorTrait for Migrator<D> {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        chain(D::TARGET)
    }
}

fn chain(target: Target) -> Vec<Box<dyn MigrationTrait>> {
    let baseline = Box::new(m20270101_000001_baseline::Migration { target });
    match target {
        #[cfg(feature = "postgres")]
        Target::Service => vec![
            baseline,
            Box::new(m20270102_000001_apps::Migration),
            Box::new(m20270103_000001_sealed_runs::Migration {
                old_runs: "intelligence_runs",
            }),
            Box::new(m20270104_000001_plain_memory::Migration),
        ],
        #[cfg(all(feature = "d1", feature = "sqlite"))]
        Target::Cloud => vec![
            baseline,
            Box::new(m20270102_000001_apps::Migration),
            Box::new(m20270103_000001_sealed_runs::Migration { old_runs: "runs" }),
            Box::new(m20270104_000002_memory_vectors::Migration),
        ],
        #[cfg(feature = "sqlite")]
        Target::Local => vec![baseline],
        #[cfg(feature = "postgres")]
        Target::Jobs => vec![baseline],
    }
}

/// Name and SQL of each version. Cloudflare applies a version as one batch and keeps the ledger.
#[cfg(all(feature = "d1", feature = "sqlite"))]
pub fn d1_migrations() -> Vec<(String, String)> {
    let batch = |statements: Vec<String>| {
        statements
            .into_iter()
            .map(|statement| format!("{statement};\n"))
            .collect::<String>()
    };
    let tables = |tables: &[TableCreateStatement]| {
        let sql = tables.iter().map(|t| t.to_string(SqliteQueryBuilder));
        sql.collect::<Vec<_>>()
    };
    let baseline = tables(&m20270101_000001_baseline::cloud_tables());
    let mut apps = tables(&m20270102_000001_apps::tables());
    apps.push(m20270102_000001_apps::index().to_string(SqliteQueryBuilder));
    let mut runs = m20270103_000001_sealed_runs::dropped("runs")
        .map(|table| table.to_string(SqliteQueryBuilder))
        .to_vec();
    runs.extend(tables(&m20270103_000001_sealed_runs::tables()));
    runs.push(m20270103_000001_sealed_runs::index().to_string(SqliteQueryBuilder));
    let vectors = m20270104_000002_memory_vectors::changes()
        .map(|change| change.to_string(SqliteQueryBuilder))
        .to_vec();
    chain(Target::Cloud)
        .iter()
        .map(|version| version.name().to_owned())
        .zip([baseline, apps, runs, vectors].map(batch))
        .collect()
}

// A ledger version cannot establish which schema is open or whether it is intact.
pub(super) async fn validate(target: Target, manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    match target {
        #[cfg(feature = "sqlite")]
        Target::Local => {
            common::validate(manager).await?;
            sqlite::validate(manager).await
        }
        #[cfg(feature = "postgres")]
        Target::Jobs => {
            common::validate(manager).await?;
            postgres::validate(manager).await
        }
        #[cfg(feature = "postgres")]
        Target::Service => native::validate(manager).await,
        #[cfg(all(feature = "d1", feature = "sqlite"))]
        Target::Cloud => Err(DbErr::Migration("Cloudflare owns this schema".into())),
    }
}

#[cfg(all(test, feature = "d1", feature = "sqlite"))]
mod cloud_tests {
    use super::*;
    use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};

    async fn empty() -> Result<DatabaseConnection, DbErr> {
        sea_orm::Database::connect("sqlite::memory:").await
    }
    /// The definition of every object of a type, in the order of their names.
    async fn schema(db: &DatabaseConnection, kind: &str) -> Result<Vec<String>, DbErr> {
        let sql = "SELECT sql FROM sqlite_schema WHERE type = ? AND sql IS NOT NULL ORDER BY name";
        let query = Statement::from_sql_and_values(DbBackend::Sqlite, sql, [kind.into()]);
        let rows = db.query_all(query).await?;
        rows.iter().map(|row| row.try_get("", "sql")).collect()
    }

    #[tokio::test]
    async fn cloud_models_match_the_staged_schema() -> Result<(), DbErr> {
        use crate::entities::{
            access::{app_keys, app_requests, apps},
            cloud::memory,
            inbox, run,
        };
        let schema_of = sea_orm::Schema::new(DbBackend::Sqlite);
        let (staged, expected) = (empty().await?, empty().await?);
        for (_, sql) in d1_migrations() {
            staged.execute_unprepared(&sql).await?;
        }
        for table in [
            schema_of.create_table_from_entity(memory::Entity),
            schema_of.create_table_from_entity(apps::Entity),
            schema_of.create_table_from_entity(app_keys::Entity),
            schema_of.create_table_from_entity(app_requests::Entity),
            schema_of.create_table_from_entity(run::Entity),
            schema_of.create_table_from_entity(inbox::Entity),
        ] {
            expected.execute(DbBackend::Sqlite.build(&table)).await?;
        }
        assert_eq!(
            schema(&staged, "table").await?,
            schema(&expected, "table").await?,
            "Update the migration chain when changing a cloud model"
        );
        Ok(())
    }

    #[tokio::test]
    async fn cloudflare_batches_match_seaorm_up() -> Result<(), DbErr> {
        let (direct, staged) = (empty().await?, empty().await?);
        let batches = d1_migrations();
        let versions = chain(Target::Cloud);
        assert_eq!(batches.len(), versions.len());
        for (version, (name, sql)) in versions.iter().zip(batches) {
            assert_eq!(version.name(), name);
            version.up(&SchemaManager::new(&direct)).await?;
            staged.execute_unprepared(&sql).await?;
        }
        for kind in ["table", "index"] {
            let found = schema(&staged, kind).await?;
            assert!(!found.is_empty());
            assert_eq!(schema(&direct, kind).await?, found);
        }
        Ok(())
    }
}
