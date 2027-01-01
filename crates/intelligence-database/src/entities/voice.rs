pub mod kat_calls {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "kat_calls")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub operation: String,
        #[sea_orm(column_type = "Text")]
        pub target: String,
        #[sea_orm(column_type = "Text", unique)]
        pub call_id: Option<String>,
        pub expires: i64,
        #[sea_orm(column_type = "Text", default_value = "queued")]
        pub state: String,
        #[sea_orm(column_type = "Text", unique)]
        pub grant_hash: Option<String>,
        #[sea_orm(default_value = 0)]
        pub used: i64,
        pub duration: Option<i64>,
        #[sea_orm(default_value = 0)]
        pub delivered: i64,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod kat_owner {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "kat_owner")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub singleton: i64,
        #[sea_orm(column_type = "Text")]
        pub account: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub caller: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod booking_evidence {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "booking_evidence")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub operation: String,
        #[sea_orm(column_type = "Text")]
        pub issuer: String,
        pub revision: i64,
        #[sea_orm(column_type = "Text")]
        pub status: String,
        pub expires: i64,
        #[sea_orm(column_type = "Text")]
        pub reference: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub fingerprint: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
