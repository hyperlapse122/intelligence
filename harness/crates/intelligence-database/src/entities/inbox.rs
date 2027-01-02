use sea_orm::entity::prelude::*;
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "run_inbox")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub tenant: String,
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub run_id: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub position: i64,
    #[sea_orm(column_type = "Text")]
    pub message_id: String,
    #[sea_orm(column_type = "Text")]
    pub content: String,
}
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// The messages go with their run.
    #[sea_orm(
        belongs_to = "super::run::runs::Entity",
        from = "(Column::Tenant, Column::RunId)",
        to = "(super::run::runs::Column::Tenant, super::run::runs::Column::Id)",
        on_delete = "Cascade"
    )]
    Run,
}
impl ActiveModelBehavior for ActiveModel {}
