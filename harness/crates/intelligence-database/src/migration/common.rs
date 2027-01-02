use crate::entities::work::*;
use sea_orm_migration::prelude::*;
pub(super) async fn create(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    #[cfg(feature = "postgres")]
    use crate::entities::service::OrderingColumn;
    #[cfg(feature = "postgres")]
    let pg = manager.get_database_backend() == sea_orm::DbBackend::Postgres;
    {
        use run_groups::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Id).text().not_null().primary_key())
                    .col(ColumnDef::new(C::Terms).text().not_null())
                    .col(ColumnDef::new(C::Cancelled).integer().not_null().default(0))
                    .to_owned(),
            )
            .await?;
    }
    {
        use job_poll::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Id).text().not_null().primary_key())
                    .col(ColumnDef::new(C::Generation).big_integer().not_null())
                    .col(ColumnDef::new(C::Due).double())
                    .col(ColumnDef::new(C::Failures).integer().not_null())
                    .col(ColumnDef::new(C::Error).text())
                    .to_owned(),
            )
            .await?;
    }
    {
        use charges::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Run).text().not_null())
                    .col(ColumnDef::new(C::Version).big_integer().not_null())
                    .col(ColumnDef::new(C::Day).big_integer())
                    .col(ColumnDef::new(C::Reserved).big_integer())
                    .col(ColumnDef::new(C::Actual).big_integer())
                    .primary_key(Index::create().col(C::Run).col(C::Version))
                    .to_owned(),
            )
            .await?;
    }
    {
        use turns::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(
                        ColumnDef::new(C::Position)
                            .big_integer()
                            .auto_increment()
                            .not_null()
                            .primary_key(),
                    )
                    .col(ColumnDef::new(C::Session).text().not_null())
                    .col(ColumnDef::new(C::Operation).text().not_null())
                    .col(ColumnDef::new(C::Input).text().not_null())
                    .col(ColumnDef::new(C::Policy).text().not_null())
                    .col(ColumnDef::new(C::Run).text().not_null().unique_key())
                    .col(ColumnDef::new(C::Goal).text())
                    .col(ColumnDef::new(C::State).text().not_null())
                    .col(ColumnDef::new(C::Answer).text())
                    .index(Index::create().unique().col(C::Session).col(C::Operation))
                    .to_owned(),
            )
            .await?;
    }
    {
        use conversation_resets::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Session).text().not_null().primary_key())
                    .col(ColumnDef::new(C::Through).big_integer().not_null())
                    .to_owned(),
            )
            .await?;
    }
    {
        use history::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Run).text().not_null())
                    .col(ColumnDef::new(C::Version).big_integer().not_null())
                    .col(ColumnDef::new(C::Status).text())
                    .col(ColumnDef::new(C::Tokens).big_integer())
                    .col(ColumnDef::new(C::At).big_integer())
                    .primary_key(Index::create().col(C::Run).col(C::Version))
                    .to_owned(),
            )
            .await?;
    }
    {
        use messages::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Run).text().not_null())
                    .col(ColumnDef::new(C::Position).big_integer().not_null())
                    .col(ColumnDef::new(C::Message).text())
                    .primary_key(Index::create().col(C::Run).col(C::Position))
                    .to_owned(),
            )
            .await?;
    }
    {
        use jobs::{Column as C, Entity};
        let mut table = Table::create();
        table.table(Entity);
        #[cfg(feature = "postgres")]
        if pg {
            table.col(
                ColumnDef::new(OrderingColumn::Rowid)
                    .big_integer()
                    .auto_increment()
                    .not_null()
                    .unique_key(),
            );
        }
        table
            .col(ColumnDef::new(C::Id).text().not_null().primary_key())
            .col(ColumnDef::new(C::Terms).text().not_null())
            .col(ColumnDef::new(C::State).text().not_null())
            .col(ColumnDef::new(C::Generation).big_integer().default(0))
            .col(ColumnDef::new(C::Deadline).double())
            .col(ColumnDef::new(C::Progress).double())
            .col(ColumnDef::new(C::Statuses).text().default("{}"))
            .col(ColumnDef::new(C::Acknowledged).integer().default(0));

        manager.create_table(table).await?;
    }
    {
        use owner::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Id).integer().not_null().primary_key())
                    .col(ColumnDef::new(C::Tenant).text().not_null())
                    .check(Expr::col(C::Id).eq(1))
                    .to_owned(),
            )
            .await?;
    }
    {
        use conversation_timers::{Column as C, Entity};
        let mut table = Table::create();
        table.table(Entity);

        table
            .col(ColumnDef::new(C::Run).text().not_null().primary_key())
            .col(ColumnDef::new(C::Session).text().not_null())
            .col(ColumnDef::new(C::Operation).text().not_null())
            .col(ColumnDef::new(C::Input).text().not_null())
            .col(ColumnDef::new(C::Due).big_integer().not_null())
            .col(ColumnDef::new(C::State).text().not_null());
        #[cfg(feature = "postgres")]
        if pg {
            table.col(
                ColumnDef::new(OrderingColumn::Seq)
                    .big_integer()
                    .auto_increment()
                    .not_null()
                    .unique_key(),
            );
        }
        manager.create_table(table).await?;
    }
    manager
        .create_index(
            Index::create()
                .name("active_turn")
                .table(turns::Entity)
                .unique()
                .col(turns::Column::Session)
                .and_where(Expr::col(turns::Column::State).eq("active"))
                .to_owned(),
        )
        .await?;
    Ok(())
}
pub(super) async fn validate(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    use sea_orm::{EntityTrait, QuerySelect};
    let db = manager.get_connection();
    conversation_timers::Entity::find().limit(0).all(db).await?;
    owner::Entity::find().limit(0).all(db).await?;
    jobs::Entity::find().limit(0).all(db).await?;
    run_groups::Entity::find().limit(0).all(db).await?;
    job_poll::Entity::find().limit(0).all(db).await?;
    charges::Entity::find().limit(0).all(db).await?;
    turns::Entity::find().limit(0).all(db).await?;
    conversation_resets::Entity::find().limit(0).all(db).await?;
    history::Entity::find().limit(0).all(db).await?;
    messages::Entity::find().limit(0).all(db).await?;
    Ok(())
}
