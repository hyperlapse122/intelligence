pub mod runs {
    use sea_orm::entity::prelude::*;
    /// Times are Unix seconds of the database clock.
    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "runs")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub tenant: String,
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub id: String,
        pub version: i64,
        /// Sealed content, or the JSON of a background run.
        #[sea_orm(column_type = "Text")]
        pub state: String,
        /// Until when a host may work on the started step.
        pub lease_until: Option<i64>,
        pub expires: i64,
        /// The conversation whose timer started the run.
        #[sea_orm(column_type = "Text")]
        pub session: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
/// Ids of deleted runs. They cannot start again until `expires`.
pub mod deleted_runs {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "deleted_runs")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub tenant: String,
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub id: String,
        pub expires: i64,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
