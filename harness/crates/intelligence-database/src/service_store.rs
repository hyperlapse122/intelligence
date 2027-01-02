//! Tenant-bound memory and artifacts in PostgreSQL. Writes need the transaction of their step.
use crate::entities::service::{
    intelligence_artifacts as artifacts, intelligence_memory as memory,
};
use sea_orm::{
    QueryOrder, QuerySelect, Set,
    entity::prelude::*,
    sea_query::{Expr, ExprTrait, OnConflict},
};

pub struct Store<'a, C> {
    db: &'a C,
    tenant: &'a str,
}

impl<'a, C: ConnectionTrait> Store<'a, C> {
    pub fn new(db: &'a C, access: &'a crate::access::Access) -> Self {
        Self {
            db,
            tenant: access.space(),
        }
    }
    pub fn tenant(&self) -> &str {
        self.tenant
    }
    fn key(&self, id: &str) -> (String, String) {
        (self.tenant.to_owned(), id.to_owned())
    }
    pub async fn artifact(&self, key: &str) -> Result<Option<(Json, Option<String>)>, DbErr> {
        Ok(artifacts::Entity::find_by_id(self.key(key))
            .one(self.db)
            .await?
            .map(|a| (a.value, a.object_key)))
    }
    pub async fn recall(&self, key: &str) -> Result<Option<Json>, DbErr> {
        memory::Entity::find_by_id(self.key(key))
            .select_only()
            .column(memory::Column::Value)
            .into_tuple()
            .one(self.db)
            .await
    }
    /// Nearest entries first when the deployment embeds memory, then entries that share words.
    pub async fn search(
        &self,
        query: &str,
        embedding: Option<(&str, Vec<f32>)>,
    ) -> Result<Vec<(String, Json)>, DbErr> {
        let model = embedding.as_ref().map(|(model, _)| *model);
        let mut rows = match embedding {
            Some((model, vector)) => self.nearest(model, vector).await?,
            None => Vec::new(),
        };
        rows.extend(self.matching(query, model).await?);
        Ok(rows)
    }
    /// Entries ranked by how many words of the query they contain, without those that `model`
    /// embedded.
    async fn matching(
        &self,
        query: &str,
        model: Option<&str>,
    ) -> Result<Vec<(String, Json)>, DbErr> {
        use memory::Column::*;
        let mut score = Expr::cust("0");
        for word in query.split_whitespace().take(16) {
            score = score.add(Expr::cust_with_values(
                "(strpos(lower(key || ' ' || (value #>> '{}')), lower($1)) > 0)::int",
                [word],
            ));
        }
        let mut rows = memory::Entity::find()
            .select_only()
            .columns([Key, Value])
            .filter(Tenant.eq(self.tenant))
            .filter(score.clone().gt(0));
        if let Some(model) = model {
            rows = rows.filter(EmbeddingModel.is_null().or(EmbeddingModel.ne(model)));
        }
        rows.order_by(score, sea_orm::Order::Desc)
            .order_by_asc(Key)
            .limit(5)
            .into_tuple()
            .all(self.db)
            .await
    }
    async fn nearest(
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

impl Store<'_, sea_orm::DatabaseTransaction> {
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
    pub async fn remember(
        &self,
        key: &str,
        value: Json,
        embedding: Option<(String, Vec<f32>)>,
    ) -> Result<(), DbErr> {
        use memory::Column::*;
        let (model, embedding) = embedding.unzip();
        memory::Entity::insert(memory::ActiveModel {
            tenant: Set(self.tenant.into()),
            key: Set(key.into()),
            value: Set(value),
            embedding_model: Set(model),
            embedding: Set(embedding.map(PgVector::from)),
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
}
