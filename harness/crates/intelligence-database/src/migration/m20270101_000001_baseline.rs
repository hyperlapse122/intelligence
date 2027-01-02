use super::*;
#[derive(DeriveMigrationName)]
pub(super) struct Migration {
    pub(super) target: Target,
}
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        match self.target {
            #[cfg(feature = "postgres")]
            Target::Service => native::create(m).await,
            #[cfg(feature = "postgres")]
            Target::Jobs => {
                common::create(m).await?;
                postgres::create(m).await
            }
            #[cfg(feature = "sqlite")]
            Target::Local => {
                common::create(m).await?;
                sqlite::create(m).await
            }
            #[cfg(all(feature = "d1", feature = "sqlite"))]
            Target::Cloud => {
                for table in cloud_tables() {
                    m.create_table(table).await?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(all(feature = "d1", feature = "sqlite"))]
pub(super) fn cloud_tables() -> [TableCreateStatement; 3] {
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
