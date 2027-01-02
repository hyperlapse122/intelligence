use crate::entities::service::*;
use sea_orm_migration::prelude::*;
pub(super) async fn create(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .create_table(super::m20270101_000001_baseline::inbox_table())
        .await?;
    use sea_query::extension::postgres::Extension;
    let extension = Extension::create()
        .name("vector")
        .if_not_exists()
        .to_string(PostgresQueryBuilder);
    manager
        .get_connection()
        .execute_unprepared(&extension)
        .await?;
    {
        // Keep released DDL independent of the live entity models.
        #[derive(DeriveIden)]
        enum IntelligenceRuns {
            Table,
            Tenant,
            Id,
            Version,
            State,
        }
        use IntelligenceRuns as C;
        manager
            .create_table(
                Table::create()
                    .table(C::Table)
                    .col(ColumnDef::new(C::Tenant).text().not_null())
                    .col(ColumnDef::new(C::Id).text().not_null())
                    .col(
                        ColumnDef::new(C::Version)
                            .big_integer()
                            .not_null()
                            .default(0),
                    )
                    .col(ColumnDef::new(C::State).json_binary().not_null())
                    .primary_key(Index::create().col(C::Tenant).col(C::Id))
                    .to_owned(),
            )
            .await?;
    }
    {
        use intelligence_memory::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Tenant).text().not_null())
                    .col(ColumnDef::new(C::Key).text().not_null())
                    .col(ColumnDef::new(C::Value).json_binary().not_null())
                    .col(ColumnDef::new(C::EmbeddingModel).text().not_null())
                    .col(ColumnDef::new(C::Embedding).vector(None).not_null())
                    .primary_key(Index::create().col(C::Tenant).col(C::Key))
                    .to_owned(),
            )
            .await?;
    }
    {
        use intelligence_artifacts::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Tenant).text().not_null())
                    .col(ColumnDef::new(C::Key).text().not_null())
                    .col(ColumnDef::new(C::Value).json_binary().not_null())
                    .col(ColumnDef::new(C::ObjectKey).text())
                    .primary_key(Index::create().col(C::Tenant).col(C::Key))
                    .to_owned(),
            )
            .await?;
    }
    Ok(())
}
pub(super) async fn validate(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    use crate::entities::{
        access::{app_keys, app_requests, apps},
        run::{deleted_runs, runs},
    };
    use sea_orm::{EntityTrait, QuerySelect};
    let db = manager.get_connection();
    apps::Entity::find().limit(0).all(db).await?;
    app_keys::Entity::find().limit(0).all(db).await?;
    app_requests::Entity::find().limit(0).all(db).await?;
    crate::entities::inbox::Entity::find()
        .limit(0)
        .all(db)
        .await?;
    runs::Entity::find().limit(0).all(db).await?;
    deleted_runs::Entity::find().limit(0).all(db).await?;
    intelligence_memory::Entity::find().limit(0).all(db).await?;
    intelligence_artifacts::Entity::find()
        .limit(0)
        .all(db)
        .await?;
    Ok(())
}
