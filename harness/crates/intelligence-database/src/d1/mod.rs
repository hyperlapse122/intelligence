//! Tenant-scoped access to the Worker state binding.
#[cfg(target_arch = "wasm32")]
mod proxy;
use crate::entities::cloud::memory;
#[cfg(target_arch = "wasm32")]
pub use proxy::connect;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
    sea_query::{Expr, ExprTrait, OnConflict, Query},
};

/// Work that no request asks for needs an app that could still sign one. Any key of the app
/// counts, so that a key change does not leave accepted memory out of the index.
const APP_HAS_KEY: &str = "substr(tenant, 1, instr(tenant, '_') - 1) IN (SELECT app FROM app_keys)";

pub struct Store {
    db: DatabaseConnection,
    tenant: String,
}

impl Store {
    pub fn new(db: DatabaseConnection, access: &crate::access::Access) -> Self {
        Self {
            db,
            tenant: access.space().into(),
        }
    }
    /// Spaces of apps with a registered key and memory that waits for the index, in random order so that
    /// one that keeps failing cannot hold back the others.
    pub async fn pending(db: &DatabaseConnection, limit: u64) -> Result<Vec<Self>, DbErr> {
        use memory::Column::{Indexed, Tenant};
        let spaces: Vec<String> = memory::Entity::find()
            .select_only()
            .column(Tenant)
            .filter(Indexed.is_null().or(Indexed.eq(false)))
            .filter(Expr::cust(APP_HAS_KEY))
            .group_by(Tenant)
            .order_by_asc(Expr::cust("random()"))
            .limit(limit)
            .into_tuple()
            .all(db)
            .await?;
        Ok(spaces
            .into_iter()
            .map(|tenant| Self {
                db: db.clone(),
                tenant,
            })
            .collect())
    }
    pub fn runs(&self) -> crate::runs::Runs<'_, DatabaseConnection> {
        crate::runs::Runs::new(&self.db, &self.tenant)
    }
    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    /// Vectorize supplies ranking only. Resolve identifiers inside this space in one read.
    pub async fn ranked_memory(
        &self,
        hits: &[(String, f64)],
    ) -> Result<Vec<(String, f64, String, String)>, DbErr> {
        use memory::Column::{Key, Tenant, Value};
        let ids: Vec<i64> = hits
            .iter()
            .take(5)
            .filter_map(|(id, _)| id.strip_prefix("memory-")?.parse::<i64>().ok())
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let q = Query::select()
            .expr_as(
                Expr::cust("CAST(rowid AS TEXT)"),
                sea_orm::sea_query::Alias::new("vector_id"),
            )
            .columns([Key, Value])
            .from(memory::Entity)
            .and_where(Expr::col(Tenant).eq(self.tenant()))
            .and_where(Expr::col(sea_orm::sea_query::Alias::new("rowid")).is_in(ids))
            .to_owned();
        let mut records = std::collections::BTreeMap::new();
        for row in self.db.query_all(DbBackend::Sqlite.build(&q)).await? {
            let rowid: String = row.try_get("", "vector_id")?;
            records.insert(
                format!("memory-{rowid}"),
                (row.try_get("", "key")?, row.try_get("", "value")?),
            );
        }
        Ok(hits
            .iter()
            .take(5)
            .filter_map(|(id, score)| {
                let (key, value) = records.remove(id)?;
                Some((id.clone(), *score, key, value))
            })
            .collect())
    }
    /// Entries ranked by the share of the words of the query that they contain, in the shape of
    /// [`Self::ranked_memory`].
    pub async fn matching(&self, query: &str) -> Result<Vec<(String, f64, String, String)>, DbErr> {
        use memory::Column::{Key, Tenant, Value};
        let words: Vec<_> = query.split_whitespace().take(16).collect();
        let mut score = Expr::cust("0");
        for word in &words {
            score = score.add(Expr::cust_with_values(
                "(instr(lower(key || ' ' || value), lower(?)) > 0)",
                [*word],
            ));
        }
        // D1 returns the columns of a row in the order of their names.
        let rows: Vec<(String, i64, String, String)> = memory::Entity::find()
            .select_only()
            .column(Key)
            .expr_as(score.clone(), "score")
            .column(Value)
            .expr_as(Expr::cust("'memory-' || rowid"), "vector_id")
            .filter(Tenant.eq(&self.tenant))
            .filter(score.clone().gt(0))
            .order_by(score, sea_orm::Order::Desc)
            .order_by_asc(Key)
            .limit(5)
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(key, score, value, id)| (id, score as f64 / words.len() as f64, key, value))
            .collect())
    }
    /// Retry an idempotent index update once. A superseded write must not be replayed.
    pub async fn remember_indexed(
        &self,
        key: &str,
        value: &str,
        mut upsert: impl AsyncFnMut(&str) -> Result<(), DbErr>,
    ) -> Result<(), DbErr> {
        let id = self.remember(key, value).await?;
        self.index(key, value, &id, &mut upsert).await
    }

    pub async fn pending_index(&self) -> Result<Option<(String, String, String)>, DbErr> {
        use memory::Column::*;
        memory::Entity::find()
            .select_only()
            .columns([Key, Value])
            .expr_as(Expr::cust("CAST(rowid AS TEXT)"), "vector_id")
            .filter(Tenant.eq(&self.tenant))
            .filter(Indexed.is_null().or(Indexed.eq(false)))
            .filter(Expr::cust(APP_HAS_KEY))
            .order_by_asc(Key)
            .into_tuple()
            .one(&self.db)
            .await
    }

    pub async fn index(
        &self,
        key: &str,
        value: &str,
        id: &str,
        mut upsert: impl AsyncFnMut(&str) -> Result<(), DbErr>,
    ) -> Result<(), DbErr> {
        if let Err(error) = upsert(id).await {
            if self.recall(key).await?.as_deref() != Some(value) {
                return Err(error);
            }
            upsert(id).await?;
        }
        use memory::Column::*;
        memory::Entity::update_many()
            .col_expr(Indexed, Value.eq(value))
            .filter(Tenant.eq(&self.tenant))
            .filter(Key.eq(key))
            .exec(&self.db)
            .await?;
        Ok(())
    }

    pub async fn remember(&self, key: &str, value: &str) -> Result<String, DbErr> {
        use memory::Column::*;
        let q = Query::insert()
            .into_table(memory::Entity)
            .columns([Tenant, Key, Value])
            .values_panic([self.tenant.clone().into(), key.into(), value.into()])
            .on_conflict(
                OnConflict::columns([Tenant, Key])
                    .update_column(Value)
                    .value(Indexed, false)
                    .to_owned(),
            )
            .returning(Query::returning().expr(Expr::cust("CAST(rowid AS TEXT) AS vector_id")))
            .to_owned();
        self.db
            .query_one(DbBackend::Sqlite.build(&q))
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Memory identifier".into()))?
            .try_get("", "vector_id")
    }
    pub async fn recall(&self, key: &str) -> Result<Option<String>, DbErr> {
        Ok(
            memory::Entity::find_by_id((self.tenant.clone(), key.to_owned()))
                .one(&self.db)
                .await?
                .map(|m| m.value),
        )
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retry_reuses_the_vector_id_and_does_not_replay_superseded_writes() -> Result<(), DbErr>
    {
        let db = sea_orm::Database::connect("sqlite::memory:").await?;
        for (_, sql) in crate::d1_migrations() {
            db.execute_unprepared(&sql).await?;
        }
        let store = Store {
            db: db.clone(),
            tenant: "alice_home".into(),
        };
        db.execute_unprepared(
            "INSERT INTO app_keys (app, id, public_key) VALUES ('alice', 'k1', 'x')",
        )
        .await?;
        let mut attempts = Vec::new();
        store
            .remember_indexed("memo", "value", async |id| {
                attempts.push(id.to_owned());
                if attempts.len() == 1 {
                    Err(DbErr::Custom("timeout".into()))
                } else {
                    Ok(())
                }
            })
            .await?;
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0], attempts[1]);
        assert!(store.pending_index().await?.is_none());
        let mut calls = 0;
        let result = store
            .remember_indexed("memo", "stale", async |_| {
                calls += 1;
                store.remember("memo", "current").await?;
                Err(DbErr::Custom("timeout".into()))
            })
            .await;
        assert!(result.is_err());
        assert_eq!(calls, 1);
        let (key, value, id) = store.pending_index().await?.unwrap();
        assert_eq!(value, "current");
        store.index(&key, &value, &id, async |_| Ok(())).await?;
        assert!(store.pending_index().await?.is_none());
        assert_eq!(store.recall("memo").await?.as_deref(), Some("current"));
        Ok(())
    }

    #[tokio::test]
    async fn index_repair_needs_a_registered_key_of_the_app() -> Result<(), DbErr> {
        let db = sea_orm::Database::connect("sqlite::memory:").await?;
        for (_, sql) in crate::d1_migrations() {
            db.execute_unprepared(&sql).await?;
        }
        let store = Store {
            db: db.clone(),
            tenant: "notes_home".into(),
        };
        store.remember("memo", "value").await?;
        let key = "INSERT INTO app_keys (app, id, public_key) VALUES ('notes', 'k1', 'x')";
        for (change, allowed) in [
            (
                "INSERT INTO apps (id, routes) VALUES ('notes', '[]')",
                false,
            ),
            (key, true),
            ("UPDATE app_keys SET id = 'k2'", true),
            ("DELETE FROM app_keys", false),
        ] {
            db.execute_unprepared(change).await?;
            // A search repairs its own space, and the schedule looks for spaces first.
            assert_eq!(store.pending_index().await?.is_some(), allowed, "{change}");
            assert_eq!(Store::pending(&db, 1).await?.len(), usize::from(allowed));
        }
        Ok(())
    }

    #[tokio::test]
    async fn memory_without_an_index_is_found_by_its_words() -> Result<(), DbErr> {
        let db = sea_orm::Database::connect("sqlite::memory:").await?;
        for (_, sql) in crate::d1_migrations() {
            db.execute_unprepared(&sql).await?;
        }
        let space = |tenant: &str| Store {
            db: db.clone(),
            tenant: tenant.into(),
        };
        let store = space("alice_home");
        store.remember("color", "Blue orchid").await?;
        store.remember("flower", "a red ORCHID in spring").await?;
        store.remember("meal", "soup").await?;
        space("bob_home").remember("other", "red orchid").await?;
        let found = store.matching("red orchid").await?;
        let found: Vec<_> = found
            .iter()
            .map(|(_, score, key, _)| (key.as_str(), *score))
            .collect();
        assert_eq!(found, [("flower", 1.), ("color", 0.5)]);
        assert!(store.matching("x' = 'x").await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn memory_of_one_space_is_invisible_in_another() -> Result<(), DbErr> {
        let db = sea_orm::Database::connect("sqlite::memory:").await?;
        for (_, sql) in crate::d1_migrations() {
            db.execute_unprepared(&sql).await?;
        }
        let alice = Store {
            db: db.clone(),
            tenant: "alice".into(),
        };
        let bob = Store {
            db,
            tenant: "bob".into(),
        };
        let id = alice.remember("k", "first").await?;
        assert_eq!(alice.remember("k", "second").await?, id);
        assert_eq!(bob.recall("k").await?, None);
        let other = bob.remember("k", "private").await?;
        assert_ne!(other, id);
        let hits = vec![
            (format!("memory-{other}"), 1.),
            (format!("memory-{id}"), 0.8),
            (format!("memory-{id}"), 0.7),
            ("invalid".to_owned(), 0.5),
        ];
        assert_eq!(
            alice.ranked_memory(&hits).await?,
            vec![(format!("memory-{id}"), 0.8, "k".into(), "second".into())]
        );
        assert_eq!(alice.recall("k").await?.as_deref(), Some("second"));
        Ok(())
    }
}
