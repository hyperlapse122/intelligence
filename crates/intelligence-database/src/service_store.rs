//! Tenant-bound PostgreSQL operations. The caller owns the transaction and savepoints.
use crate::entities::service::{
    intelligence_artifacts as artifacts, intelligence_memory as memory, intelligence_runs as runs,
};
use sea_orm::{
    QueryOrder, QuerySelect, Set,
    entity::prelude::*,
    sea_query::{Expr, LockBehavior, LockType, OnConflict},
};

pub struct Store<'a, C> {
    db: &'a C,
    tenant: &'a str,
}

impl<'a, C: ConnectionTrait> Store<'a, C> {
    pub fn new(db: &'a C, space: intelligence_core::space::Space<'a>) -> Self {
        Self {
            db,
            tenant: space.id(),
        }
    }
    pub fn inbox(&self) -> crate::inbox::Inbox<'_, C> {
        crate::inbox::Inbox {
            db: self.db,
            tenant: self.tenant,
        }
    }
    pub fn tenant(&self) -> &str {
        self.tenant
    }
    fn key(&self, id: &str) -> (String, String) {
        (self.tenant.to_owned(), id.to_owned())
    }
    pub async fn create(&self, id: &str, state: Json) -> Result<(), DbErr> {
        runs::Entity::insert(runs::ActiveModel {
            tenant: Set(self.tenant.into()),
            id: Set(id.into()),
            state: Set(state),
            ..Default::default()
        })
        .exec_without_returning(self.db)
        .await?;
        Ok(())
    }
    pub async fn read(&self, id: &str) -> Result<Option<runs::Model>, DbErr> {
        runs::Entity::find_by_id(self.key(id)).one(self.db).await
    }
}

impl Store<'_, sea_orm::DatabaseTransaction> {
    pub async fn lock_run(&self, id: &str) -> Result<Option<runs::Model>, DbErr> {
        runs::Entity::find_by_id(self.key(id))
            .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
            .one(self.db)
            .await
    }
    pub async fn save(&self, id: &str, version: i64, state: Json) -> Result<Option<i64>, DbErr> {
        use runs::Column::*;
        let result = runs::Entity::update_many()
            .col_expr(Version, Expr::col(Version).add(1))
            .col_expr(State, Expr::value(state))
            .filter(Tenant.eq(self.tenant))
            .filter(Id.eq(id))
            .filter(Version.eq(version))
            .exec(self.db)
            .await?;
        Ok(if result.rows_affected == 1 {
            version.checked_add(1)
        } else {
            None
        })
    }
    pub async fn put_artifact(
        &self,
        key: &str,
        value: Json,
        object_key: Option<String>,
    ) -> Result<(), DbErr> {
        use artifacts::Column::*;
        artifacts::Entity::insert(artifacts::ActiveModel {
            tenant: Set(self.tenant.into()),
            key: Set(key.into()),
            value: Set(value),
            object_key: Set(object_key),
        })
        .on_conflict(
            OnConflict::columns([Tenant, Key])
                .update_columns([Value, ObjectKey])
                .to_owned(),
        )
        .exec_without_returning(self.db)
        .await?;
        Ok(())
    }
    pub async fn artifact(&self, key: &str) -> Result<Option<(Json, Option<String>)>, DbErr> {
        Ok(artifacts::Entity::find_by_id(self.key(key))
            .one(self.db)
            .await?
            .map(|a| (a.value, a.object_key)))
    }
    pub async fn remember(
        &self,
        key: &str,
        value: Json,
        model: &str,
        embedding: Vec<f32>,
    ) -> Result<(), DbErr> {
        use memory::Column::*;
        memory::Entity::insert(memory::ActiveModel {
            tenant: Set(self.tenant.into()),
            key: Set(key.into()),
            value: Set(value),
            embedding_model: Set(model.into()),
            embedding: Set(embedding.into()),
        })
        .on_conflict(
            OnConflict::columns([Tenant, Key])
                .update_columns([Value, EmbeddingModel, Embedding])
                .to_owned(),
        )
        .exec_without_returning(self.db)
        .await?;
        Ok(())
    }
    pub async fn recall(&self, key: &str) -> Result<Option<Json>, DbErr> {
        memory::Entity::find_by_id(self.key(key))
            .select_only()
            .column(memory::Column::Value)
            .into_tuple()
            .one(self.db)
            .await
    }
    pub async fn search(
        &self,
        model: &str,
        embedding: Vec<f32>,
    ) -> Result<Vec<(String, Json)>, DbErr> {
        use memory::Column::*;
        let vector = PgVector::from(embedding);
        // Guard the distance expression as the planner may evaluate it before filtering.
        memory::Entity::find()
            .select_only()
            .columns([Key, Value])
            .filter(Tenant.eq(self.tenant))
            .filter(EmbeddingModel.eq(model))
            .filter(Expr::cust_with_values(
                "vector_dims(embedding) = vector_dims($1)",
                [vector.clone()],
            ))
            .order_by(
                Expr::cust_with_values(
                    "CASE WHEN vector_dims(embedding) = vector_dims($1) THEN embedding <=> $2 END",
                    [vector.clone(), vector],
                ),
                sea_orm::Order::Asc,
            )
            .order_by_asc(Key)
            .limit(5)
            .into_tuple()
            .all(self.db)
            .await
    }
}
