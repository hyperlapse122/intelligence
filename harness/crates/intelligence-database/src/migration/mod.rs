//! One initial schema version. The target selects a physical database, never a version.
mod m20270101_000001_baseline;
#[cfg(all(feature = "d1", feature = "sqlite"))]
pub use m20270101_000001_baseline::d1_migration;
use m20270101_000001_baseline::{Migration, Target};
mod common;
#[cfg(feature = "postgres")]
mod native;
#[cfg(feature = "postgres")]
mod postgres;
#[cfg(feature = "sqlite")]
mod sqlite;

use sea_orm::DbBackend;
use sea_orm_migration::prelude::*;

pub(crate) struct Migrator<const JOBS: bool>;
impl<const JOBS: bool> MigratorTrait for Migrator<JOBS> {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(Migration {
            target: if JOBS { Target::Jobs } else { Target::Default },
        })]
    }
}

// A ledger version cannot establish which schema is open or whether it is intact.
pub(super) async fn validate_target<const JOBS: bool>(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    match (manager.get_database_backend(), JOBS) {
        #[cfg(feature = "sqlite")]
        (DbBackend::Sqlite, false) => {
            common::validate(manager).await?;
            sqlite::validate(manager).await
        }
        #[cfg(feature = "postgres")]
        (DbBackend::Postgres, true) => {
            common::validate(manager).await?;
            postgres::validate(manager).await
        }
        #[cfg(feature = "postgres")]
        (DbBackend::Postgres, false) => native::validate(manager).await,
        _ => Err(DbErr::Migration("Unsupported database target".into())),
    }
}

#[cfg(all(test, feature = "sqlite", feature = "d1"))]
#[test]
fn cloud_models_match_the_staged_schema() {
    use crate::entities::cloud::{memory, runs};
    let schema = sea_orm::Schema::new(DbBackend::Sqlite);
    let expected: String = [
        schema.create_table_from_entity(crate::entities::inbox::Entity),
        schema.create_table_from_entity(runs::Entity),
        schema.create_table_from_entity(memory::Entity),
    ]
    .into_iter()
    .map(|table| format!("{};\n", table.to_string(SqliteQueryBuilder)))
    .collect();
    assert_eq!(
        d1_migration().1,
        expected,
        "Update the migration chain when changing a cloud model"
    );
}
