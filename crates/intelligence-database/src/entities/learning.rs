pub mod learning_owner {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "learning_owner")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub singleton: i64,
        #[sea_orm(column_type = "Text")]
        pub tenant: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod proposals {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "proposals")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub id: String,
        #[sea_orm(column_type = "Text")]
        pub name: String,
        #[sea_orm(column_type = "Text")]
        pub content: String,
        #[sea_orm(column_type = "Text")]
        pub digest: String,
        #[sea_orm(column_type = "Text")]
        pub base_content: String,
        pub base_revision: i64,
        #[sea_orm(column_type = "Text", default_value = "pending")]
        pub status: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod proposal_sources {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "proposal_sources")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub draft: String,
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub source: String,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::proposals::Entity",
            from = "Column::Draft",
            to = "super::proposals::Column::Id"
        )]
        Draft,
        #[sea_orm(
            belongs_to = "super::proposals::Entity",
            from = "Column::Source",
            to = "super::proposals::Column::Id"
        )]
        Source,
    }
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod activations {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "activations")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub revision: i64,
        #[sea_orm(column_type = "Text")]
        pub name: String,
        #[sea_orm(column_type = "Text")]
        pub proposal: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::proposals::Entity",
            from = "Column::Proposal",
            to = "super::proposals::Column::Id"
        )]
        Proposal,
    }
    impl ActiveModelBehavior for ActiveModel {}
}
pub mod skill_reviews {
    use sea_orm::entity::prelude::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "skill_reviews")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub source: String,
        #[sea_orm(primary_key, auto_increment = false, column_type = "Text")]
        pub skill: String,
        #[sea_orm(column_type = "Text", unique)]
        pub operation: Option<String>,
        pub revision: Option<i64>,
        #[sea_orm(column_type = "Text")]
        pub base_digest: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub suggestion: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
/// Projection of the read-only proposal_state view.
#[derive(Debug, sea_orm::FromQueryResult)]
pub struct ProposalState {
    pub id: String,
    pub name: String,
    pub digest: String,
    pub base_revision: i64,
    pub status: String,
}

impl sea_orm::Related<proposals::Entity> for activations::Entity {
    fn to() -> sea_orm::RelationDef {
        use sea_orm::RelationTrait;
        activations::Relation::Proposal.def()
    }
}
impl sea_orm::Related<activations::Entity> for proposals::Entity {
    fn to() -> sea_orm::RelationDef {
        use sea_orm::RelationTrait;
        activations::Relation::Proposal.def().rev()
    }
}
