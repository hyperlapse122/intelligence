use super::*;
#[derive(Clone, Copy)]
pub(super) enum Target {
    Default,
    Jobs,
    #[cfg(all(feature = "d1", feature = "sqlite"))]
    Cloud,
}
#[derive(DeriveMigrationName)]
pub(super) struct Migration {
    pub(super) target: Target,
}
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        match (m.get_database_backend(), self.target) {
            #[cfg(feature = "postgres")]
            (DbBackend::Postgres, Target::Default) => native::create(m).await,
            #[cfg(feature = "postgres")]
            (DbBackend::Postgres, Target::Jobs) => {
                common::create(m).await?;
                postgres::create(m).await
            }
            #[cfg(feature = "sqlite")]
            (DbBackend::Sqlite, Target::Default) => {
                common::create(m).await?;
                sqlite::create(m).await
            }
            #[cfg(all(feature = "d1", feature = "sqlite"))]
            (DbBackend::Sqlite, Target::Cloud) => {
                for table in cloud_tables() {
                    m.create_table(table).await?;
                }
                Ok(())
            }
            _ => Err(DbErr::Migration("Unsupported database target".into())),
        }
    }
}

#[cfg(all(feature = "d1", feature = "sqlite"))]
fn cloud_tables() -> [TableCreateStatement; 3] {
    // Keep released DDL independent of the live entity models.
    #[derive(DeriveIden)]
    enum Runs {
        Table,
        Tenant,
        Id,
        State,
        Revision,
        LeaseUntil,
    }
    #[derive(DeriveIden)]
    enum Memory {
        Table,
        Tenant,
        Key,
        Value,
        Indexed,
    }
    [
        inbox_table(),
        Table::create()
            .table(Runs::Table)
            .col(ColumnDef::new(Runs::Tenant).text().not_null())
            .col(ColumnDef::new(Runs::Id).text().not_null())
            .col(ColumnDef::new(Runs::State).text().not_null())
            .col(
                ColumnDef::new(Runs::Revision)
                    .big_integer()
                    .not_null()
                    .default(0),
            )
            .col(ColumnDef::new(Runs::LeaseUntil).big_integer())
            .primary_key(
                Index::create()
                    .name("pk-runs")
                    .col(Runs::Tenant)
                    .col(Runs::Id),
            )
            .to_owned(),
        Table::create()
            .table(Memory::Table)
            .col(ColumnDef::new(Memory::Tenant).text().not_null())
            .col(ColumnDef::new(Memory::Key).text().not_null())
            .col(ColumnDef::new(Memory::Value).text().not_null())
            .col(ColumnDef::new(Memory::Indexed).boolean())
            .primary_key(
                Index::create()
                    .name("pk-memory")
                    .col(Memory::Tenant)
                    .col(Memory::Key),
            )
            .to_owned(),
    ]
}

/// Cloudflare applies this version as a batch and owns the migration ledger.
#[cfg(all(feature = "d1", feature = "sqlite"))]
pub fn d1_migration() -> (String, String) {
    let sql = cloud_tables()
        .into_iter()
        .map(|table| format!("{};\n", table.to_string(SqliteQueryBuilder)))
        .collect();
    (
        Migration {
            target: Target::Cloud,
        }
        .name()
        .to_owned(),
        sql,
    )
}

#[cfg(all(test, feature = "d1", feature = "sqlite"))]
#[tokio::test]
async fn cloudflare_batch_matches_seaorm_up() -> Result<(), DbErr> {
    use sea_orm::{ConnectionTrait, Database, Statement};
    let direct = Database::connect("sqlite::memory:").await?;
    let staged = Database::connect("sqlite::memory:").await?;
    let migration = Migration {
        target: Target::Cloud,
    };
    migration.up(&SchemaManager::new(&direct)).await?;
    let (version, sql) = d1_migration();
    assert_eq!(version, migration.name());
    staged.execute_unprepared(&sql).await?;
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

#[cfg(any(feature = "postgres", all(feature = "d1", feature = "sqlite")))]
pub(super) fn inbox_table() -> TableCreateStatement {
    #[derive(DeriveIden)]
    enum RunInbox {
        Table,
        Tenant,
        RunId,
        Position,
        MessageId,
        Content,
    }
    use RunInbox::*;
    sea_query::Table::create()
        .table(Table)
        .col(ColumnDef::new(Tenant).text().not_null())
        .col(ColumnDef::new(RunId).text().not_null())
        .col(ColumnDef::new(Position).big_integer().not_null())
        .col(ColumnDef::new(MessageId).text().not_null())
        .col(ColumnDef::new(Content).text().not_null())
        .primary_key(
            Index::create()
                .name("pk-run_inbox")
                .col(Tenant)
                .col(RunId)
                .col(Position),
        )
        .to_owned()
}
