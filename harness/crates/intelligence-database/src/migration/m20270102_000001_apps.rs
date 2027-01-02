use super::*;

/// The registry of apps and the request ids they used, for the run service and the Worker.
#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for table in tables() {
            m.create_table(table).await?;
        }
        m.create_index(index()).await
    }
}

// Keep released DDL independent of the live entity models.
#[derive(DeriveIden)]
enum Apps {
    Table,
    Id,
    Routes,
}
#[derive(DeriveIden)]
enum AppKeys {
    Table,
    App,
    Id,
    PublicKey,
}
#[derive(DeriveIden)]
enum AppRequests {
    Table,
    App,
    Id,
    Expires,
}

pub(super) fn tables() -> [TableCreateStatement; 3] {
    [
        Table::create()
            .table(Apps::Table)
            .col(ColumnDef::new(Apps::Id).text().not_null().primary_key())
            .col(ColumnDef::new(Apps::Routes).text().not_null())
            .to_owned(),
        Table::create()
            .table(AppKeys::Table)
            .col(ColumnDef::new(AppKeys::App).text().not_null())
            .col(ColumnDef::new(AppKeys::Id).text().not_null())
            .col(ColumnDef::new(AppKeys::PublicKey).text().not_null())
            .primary_key(
                Index::create()
                    .name("pk-app_keys")
                    .col(AppKeys::App)
                    .col(AppKeys::Id),
            )
            .to_owned(),
        Table::create()
            .table(AppRequests::Table)
            .col(ColumnDef::new(AppRequests::App).text().not_null())
            .col(ColumnDef::new(AppRequests::Id).text().not_null())
            .col(
                ColumnDef::new(AppRequests::Expires)
                    .big_integer()
                    .not_null(),
            )
            .primary_key(
                Index::create()
                    .name("pk-app_requests")
                    .col(AppRequests::App)
                    .col(AppRequests::Id),
            )
            .to_owned(),
    ]
}

pub(super) fn index() -> IndexCreateStatement {
    Index::create()
        .name("app_requests_expires")
        .table(AppRequests::Table)
        .col(AppRequests::Expires)
        .to_owned()
}
