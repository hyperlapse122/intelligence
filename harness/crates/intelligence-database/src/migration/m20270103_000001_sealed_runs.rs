use super::*;

/// Runs with a lease and an end, and their messages. The run tables before it held readable
/// content, which cannot be sealed without the keys of the apps, so their rows are dropped.
#[derive(DeriveMigrationName)]
pub(super) struct Migration {
    pub(super) old_runs: &'static str,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for table in dropped(self.old_runs) {
            m.drop_table(table).await?;
        }
        for table in tables() {
            m.create_table(table).await?;
        }
        m.create_index(index()).await
    }
}

// Keep released DDL independent of the live entity models.
#[derive(DeriveIden)]
enum Runs {
    Table,
    Tenant,
    Id,
    Version,
    State,
    LeaseUntil,
    Expires,
    Session,
}
#[derive(DeriveIden)]
enum RunInbox {
    Table,
}

pub(super) fn dropped(old_runs: &'static str) -> [TableDropStatement; 2] {
    [
        Table::drop().table(RunInbox::Table).to_owned(),
        Table::drop().table(Alias::new(old_runs)).to_owned(),
    ]
}

pub(super) fn tables() -> [TableCreateStatement; 2] {
    [
        Table::create()
            .table(Runs::Table)
            .col(ColumnDef::new(Runs::Tenant).text().not_null())
            .col(ColumnDef::new(Runs::Id).text().not_null())
            .col(ColumnDef::new(Runs::Version).big_integer().not_null())
            .col(ColumnDef::new(Runs::State).text())
            .col(ColumnDef::new(Runs::LeaseUntil).big_integer())
            .col(ColumnDef::new(Runs::Expires).big_integer().not_null())
            .col(ColumnDef::new(Runs::Session).text())
            .primary_key(
                Index::create()
                    .name("pk-runs")
                    .col(Runs::Tenant)
                    .col(Runs::Id),
            )
            .to_owned(),
        m20270101_000001_baseline::inbox_table(),
    ]
}

pub(super) fn index() -> IndexCreateStatement {
    Index::create()
        .name("runs_expires")
        .table(Runs::Table)
        .col(Runs::Expires)
        .to_owned()
}
