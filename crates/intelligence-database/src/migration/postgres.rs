use crate::entities::{
    service::{OrderingColumn, conversation_owner},
    work::{conversation_timers, jobs},
};
use sea_orm_migration::prelude::*;
pub(super) async fn create(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    {
        use conversation_owner::{Column as C, Entity};
        manager
            .create_table(
                Table::create()
                    .table(Entity)
                    .col(ColumnDef::new(C::Id).integer().not_null().primary_key())
                    .col(ColumnDef::new(C::Endpoint).text().not_null())
                    .col(ColumnDef::new(C::Route).text().not_null())
                    .col(ColumnDef::new(C::Principal).text())
                    .check(Expr::col(C::Id).eq(1))
                    .to_owned(),
            )
            .await?;
    }

    use conversation_timers::{Column as C, Entity};
    for (name, cols) in [
        ("timer_heads", &[C::Session, C::Due][..]),
        ("timer_due", &[C::Due][..]),
    ] {
        let mut index = Index::create();
        index.name(name).table(Entity);
        for &col in cols {
            index.col(col);
        }
        manager
            .create_index(
                index
                    .col(OrderingColumn::Seq)
                    .and_where(Expr::col(C::State).eq("scheduled"))
                    .to_owned(),
            )
            .await?;
    }
    Ok(())
}
pub(super) async fn validate(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    use sea_orm::{EntityTrait, QuerySelect};
    let db = manager.get_connection();
    for query in [
        Query::select()
            .column(OrderingColumn::Rowid)
            .from(jobs::Entity)
            .limit(0)
            .to_owned(),
        Query::select()
            .column(OrderingColumn::Seq)
            .from(conversation_timers::Entity)
            .limit(0)
            .to_owned(),
    ] {
        db.query_all(manager.get_database_backend().build(&query))
            .await?;
    }

    conversation_owner::Entity::find().limit(0).all(db).await?;

    Ok(())
}
