//! The numbered schema of each physical database.
mod common;
mod m20270101_000001_baseline;
#[cfg(feature = "access")]
mod m20270102_000001_apps;
#[cfg(feature = "access")]
mod m20270103_000001_sealed_runs;
#[cfg(feature = "postgres")]
mod m20270104_000001_plain_memory;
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
    chain(Target::Cloud)
        .iter()
        .map(|version| version.name().to_owned())
        .zip([batch(baseline), batch(apps), batch(runs)])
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

#[cfg(all(test, feature = "sqlite", feature = "d1"))]
#[test]
fn cloud_models_match_the_staged_schema() {
    use crate::entities::{
        access::{app_keys, app_requests, apps},
        cloud::memory,
        inbox, run,
    };
    let schema = sea_orm::Schema::new(sea_orm::DbBackend::Sqlite);
    let expected = [
        schema.create_table_from_entity(memory::Entity),
        schema.create_table_from_entity(apps::Entity),
        schema.create_table_from_entity(app_keys::Entity),
        schema.create_table_from_entity(app_requests::Entity),
        schema.create_table_from_entity(run::Entity),
        schema.create_table_from_entity(inbox::Entity),
    ]
    .map(|table| table.to_string(SqliteQueryBuilder));
    let batches: String = d1_migrations().into_iter().map(|(_, sql)| sql).collect();
    let mut staged: Vec<&str> = Vec::new();
    for sql in batches.split_terminator(";\n") {
        if let Some(name) = sql.strip_prefix("DROP TABLE ") {
            let created = format!("CREATE TABLE {name} ");
            staged.retain(|table| !table.replace("IF NOT EXISTS ", "").starts_with(&created));
        } else if sql.starts_with("CREATE TABLE") {
            staged.push(sql);
        }
    }
    assert_eq!(
        staged, expected,
        "Update the migration chain when changing a cloud model"
    );
}

#[cfg(all(test, feature = "d1", feature = "sqlite"))]
#[tokio::test]
async fn cloudflare_batches_match_seaorm_up() -> Result<(), DbErr> {
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    let direct = sea_orm::Database::connect("sqlite::memory:").await?;
    let staged = sea_orm::Database::connect("sqlite::memory:").await?;
    let batches = d1_migrations();
    let versions = chain(Target::Cloud);
    assert_eq!(batches.len(), versions.len());
    for (version, (name, sql)) in versions.iter().zip(batches) {
        assert_eq!(version.name(), name);
        version.up(&SchemaManager::new(&direct)).await?;
        staged.execute_unprepared(&sql).await?;
    }
    let schema = Statement::from_string(
        DbBackend::Sqlite,
        "SELECT group_concat(sql, '|') AS ddl FROM (SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name)",
    );
    let expected = direct
        .query_one(schema.clone())
        .await?
        .unwrap()
        .try_get::<String>("", "ddl")?;
    let actual = staged
        .query_one(schema)
        .await?
        .unwrap()
        .try_get::<String>("", "ddl")?;
    assert_eq!(expected, actual);
    Ok(())
}
