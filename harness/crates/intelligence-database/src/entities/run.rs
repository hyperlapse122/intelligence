use sea_orm::entity::prelude::*;
/// Times are Unix seconds of the database clock. A run that is over keeps its row, so that its id
/// cannot start again.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "runs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub tenant: String,
    #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
    pub id: String,
    pub version: i64,
    /// Sealed content, or the JSON of a background run. Nothing when the run is over.
    #[sea_orm(column_type = "Text")]
    pub state: Option<String>,
    /// Until when a host may work on the started step.
    pub lease_until: Option<i64>,
    /// The end of the run, or of the time in which its id stays used.
    pub expires: i64,
    /// The conversation whose timer started the run.
    #[sea_orm(column_type = "Text")]
    pub session: Option<String>,
}
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}
