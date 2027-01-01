pub mod monitor_events {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "monitor_events")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        #[sea_orm(column_type = "Text")]
        pub kind: String,
        #[sea_orm(column_type = "Text")]
        pub name: String,
        #[sea_orm(column_type = "Text")]
        pub event_at: String,
        #[sea_orm(column_type = "Text")]
        pub detail: String,
        #[sea_orm(column_type = "Text")]
        pub zone: String,
        #[sea_orm(column_type = "Text")]
        pub quiet_start: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub quiet_end: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub ack_at: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod monitor_identity {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "monitor_identity")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: i64,
        #[sea_orm(column_type = "Text")]
        pub value: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod monitor_reminders {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "monitor_reminders")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub name: String,
        #[sea_orm(column_type = "Text")]
        pub text: String,
        #[sea_orm(column_type = "Text")]
        pub at: String,
        #[sea_orm(column_type = "Text")]
        pub zone: String,
        #[sea_orm(column_type = "Text")]
        pub start: String,
        #[sea_orm(column_type = "Text")]
        pub next_day: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub quiet_start: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub quiet_end: Option<String>,
        pub once_only: i64,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod monitor_watches {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "monitor_watches")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub name: String,
        #[sea_orm(column_type = "Text")]
        pub path: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub zone: String,
        #[sea_orm(column_type = "Text")]
        pub quiet_start: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub quiet_end: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub baseline: Option<String>,
        #[sea_orm(default_value = 0)]
        pub unavailable: i64,
        #[sea_orm(column_type = "Text")]
        pub observed_at: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod watch_grants {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "watch_grants")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub name: String,
        #[sea_orm(column_type = "Text")]
        pub path: String,
        pub device: i64,
        pub inode: i64,
        #[sea_orm(column_type = "Text")]
        pub revision: String,
        pub cadence: i64,
        pub expires: f64,
        pub next_read: f64,
        #[sea_orm(default_value = 0)]
        pub revoked: i64,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
