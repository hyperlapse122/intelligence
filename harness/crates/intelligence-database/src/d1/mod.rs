//! Tenant-scoped access to the Worker state binding.
#[cfg(target_arch = "wasm32")]
mod proxy;
use crate::entities::cloud::memory;
#[cfg(target_arch = "wasm32")]
pub use proxy::connect;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
    sea_query::{Expr, ExprTrait, OnConflict, Query, SimpleExpr},
};

/// Work that no request asks for needs an app that could still sign one. Any key of the app
/// counts, so that a key change does not leave accepted memory out of the index.
const APP_HAS_KEY: &str = "substr(tenant, 1, instr(tenant, '_') - 1) IN (SELECT app FROM app_keys)";

/// The model that a deployment embeds with and the width of its vectors. Only vectors with the same
/// two are comparable.
#[derive(Clone, Copy)]
pub struct Embedder<'a> {
    pub model: &'a str,
    pub width: u32,
}
impl Embedder<'_> {
    /// Entries without a comparable vector in the index.
    fn missing(self) -> SimpleExpr {
        Expr::cust_with_values(
            "(embedding_model IS NOT ? OR embedding_width IS NOT ?)",
            [sea_orm::Value::from(self.model), self.width.into()],
        )
    }
}

/// Entries that a search takes from the index, and as many again that it finds by their words.
pub const PLACES: usize = 5;

/// The id of a vector, a score, and the key and value of its entry.
pub type Found = (String, f64, String, String);

fn rowid(vector: &str) -> Option<i64> {
    vector.strip_prefix("memory-")?.parse().ok()
}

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
    pub async fn pending(
        db: &DatabaseConnection,
        embedder: Embedder<'_>,
        limit: u64,
    ) -> Result<Vec<Self>, DbErr> {
        use memory::Column::Tenant;
        let spaces: Vec<String> = memory::Entity::find()
            .select_only()
            .column(Tenant)
            .filter(embedder.missing())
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

    /// Vectorize supplies ranking only. Resolve identifiers inside this space in one read, without
    /// entries that changed since.
    pub async fn ranked_memory(
        &self,
        embedder: Embedder<'_>,
        hits: &[(String, f64)],
    ) -> Result<Vec<Found>, DbErr> {
        use memory::Column::{Key, Tenant, Value};
        let ids: Vec<i64> = hits.iter().filter_map(|(id, _)| rowid(id)).collect();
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
            .and_where(embedder.missing().not())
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
            .filter_map(|(id, score)| {
                let (key, value) = records.remove(id)?;
                Some((id.clone(), *score, key, value))
            })
            .collect())
    }
    /// Entries ranked by the share of the words of the query that they contain. `near` is what
    /// [`Self::ranked_memory`] found. Its first [`PLACES`] are in the result already. The index shows
    /// a vector some time after it took it, so entries that it did not return go before the others.
    pub async fn matching(&self, query: &str, near: &[Found]) -> Result<Vec<Found>, DbErr> {
        use memory::Column::{Key, Tenant, Value};
        let words: Vec<_> = query.split_whitespace().take(16).collect();
        let mut score = Expr::cust("0");
        for word in &words {
            score = score.add(Expr::cust_with_values(
                "(instr(lower(key || ' ' || value), lower(?)) > 0)",
                [*word],
            ));
        }
        // D1 allows 100 parameters, and these are numbers.
        let among = |found: &[Found]| {
            let ids = found.iter().filter_map(|(id, ..)| rowid(id));
            let ids: Vec<_> = ids.map(|id| id.to_string()).collect();
            Expr::cust(format!("rowid IN ({})", ids.join(",")))
        };
        let (taken, _) = near.split_at(near.len().min(PLACES));
        // D1 returns the columns of a row in the order of their names.
        let rows: Vec<(String, i64, String, String)> = memory::Entity::find()
            .select_only()
            .column(Key)
            .expr_as(score.clone(), "score")
            .column(Value)
            .expr_as(Expr::cust("'memory-' || rowid"), "vector_id")
            .filter(Tenant.eq(&self.tenant))
            .filter(score.clone().gt(0))
            .filter(among(taken).not())
            .order_by_asc(among(near))
            .order_by(score, sea_orm::Order::Desc)
            .order_by_asc(Key)
            .limit(PLACES as u64)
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
        embedder: Embedder<'_>,
        key: &str,
        value: &str,
        mut upsert: impl AsyncFnMut(&str) -> Result<(), DbErr>,
    ) -> Result<(), DbErr> {
        let id = self.remember(key, value).await?;
        self.index(embedder, key, value, &id, &mut upsert).await
    }

    /// One waiting entry. A random one, so that an entry that keeps failing cannot hold back the others.
    pub async fn pending_index(
        &self,
        embedder: Embedder<'_>,
    ) -> Result<Option<(String, String, String)>, DbErr> {
        use memory::Column::*;
        memory::Entity::find()
            .select_only()
            .columns([Key, Value])
            .expr_as(Expr::cust("CAST(rowid AS TEXT)"), "vector_id")
            .filter(Tenant.eq(&self.tenant))
            .filter(embedder.missing())
            .filter(Expr::cust(APP_HAS_KEY))
            .order_by_asc(Expr::cust("random()"))
            .into_tuple()
            .one(&self.db)
            .await
    }

    pub async fn index(
        &self,
        embedder: Embedder<'_>,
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
        // A value that changed in the meantime is left with a vector of the old one.
        let current = |set: sea_orm::Value| {
            Expr::cust_with_values("CASE WHEN value = ? THEN ? END", [value.into(), set])
        };
        memory::Entity::update_many()
            .col_expr(EmbeddingModel, current(embedder.model.into()))
            .col_expr(EmbeddingWidth, current(embedder.width.into()))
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
                    .value(EmbeddingModel, None::<String>)
                    .value(EmbeddingWidth, None::<i32>)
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

    const CURRENT: Embedder = Embedder {
        model: "current",
        width: 768,
    };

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
            .remember_indexed(CURRENT, "memo", "value", async |id| {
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
        assert!(store.pending_index(CURRENT).await?.is_none());
        let mut calls = 0;
        let result = store
            .remember_indexed(CURRENT, "memo", "stale", async |_| {
                calls += 1;
                store.remember("memo", "current").await?;
                Err(DbErr::Custom("timeout".into()))
            })
            .await;
        assert!(result.is_err());
        assert_eq!(calls, 1);
        store
            .remember_indexed(CURRENT, "memo", "stale", async |_| {
                store.remember("memo", "current").await.map(|_| ())
            })
            .await?;
        let (key, value, id) = store.pending_index(CURRENT).await?.unwrap();
        assert_eq!(value, "current");
        store
            .index(CURRENT, &key, &value, &id, async |_| Ok(()))
            .await?;
        assert!(store.pending_index(CURRENT).await?.is_none());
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
            assert_eq!(
                store.pending_index(CURRENT).await?.is_some(),
                allowed,
                "{change}"
            );
            assert_eq!(
                Store::pending(&db, CURRENT, 1).await?.len(),
                usize::from(allowed)
            );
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
        let found = store.matching("red orchid", &[]).await?;
        let found: Vec<_> = found
            .iter()
            .map(|(_, score, key, _)| (key.as_str(), *score))
            .collect();
        assert_eq!(found, [("flower", 1.), ("color", 0.5)]);
        assert!(store.matching("x' = 'x", &[]).await?.is_empty());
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
        for (store, id, value) in [(&alice, &id, "second"), (&bob, &other, "private")] {
            store
                .index(CURRENT, "k", value, id, async |_| Ok(()))
                .await?;
        }
        assert_ne!(other, id);
        let hits = vec![
            (format!("memory-{other}"), 1.),
            (format!("memory-{id}"), 0.8),
            (format!("memory-{id}"), 0.7),
            ("invalid".to_owned(), 0.5),
        ];
        assert_eq!(
            alice.ranked_memory(CURRENT, &hits).await?,
            vec![(format!("memory-{id}"), 0.8, "k".into(), "second".into())]
        );
        assert_eq!(alice.recall("k").await?.as_deref(), Some("second"));
        Ok(())
    }

    #[tokio::test]
    async fn an_entry_is_found_by_its_words_until_it_has_a_comparable_vector() -> Result<(), DbErr>
    {
        let db = sea_orm::Database::connect("sqlite::memory:").await?;
        let mut migrations = crate::d1_migrations();
        let vectors = migrations.pop().unwrap();
        for (_, sql) in migrations {
            db.execute_unprepared(&sql).await?;
        }
        db.execute_unprepared(
            "INSERT INTO app_keys (app, id, public_key) VALUES ('alice', 'k1', 'x');
             INSERT INTO memory (rowid, tenant, key, value, indexed) VALUES (7, 'alice_home', 'a', 'orchid', 1)",
        )
        .await?;
        db.execute_unprepared(&vectors.1).await?;
        let store = Store {
            db: db.clone(),
            tenant: "alice_home".into(),
        };
        let hits = [("memory-7".to_owned(), 1.)];
        // Neither way finds an entry that the other one finds too.
        let check = async |embedder: Embedder<'_>, indexed: bool| {
            let near = store.ranked_memory(embedder, &hits).await?;
            let words = store.matching("orchid", &near).await?.len();
            let near = near.len();
            let waits = store.pending_index(embedder).await?.is_some();
            let spaces = Store::pending(&db, embedder, 9).await?.len();
            let found = (near, words, waits, spaces);
            assert_eq!(
                found,
                if indexed {
                    (1, 0, false, 0)
                } else {
                    (0, 1, true, 1)
                }
            );
            assert_eq!(store.matching("orchid", &[]).await?.len(), 1);
            Ok::<_, DbErr>(())
        };
        check(CURRENT, false).await?;
        let (key, value, id) = store.pending_index(CURRENT).await?.unwrap();
        assert_eq!(id, "7");
        store
            .index(CURRENT, &key, &value, &id, async |_| Ok(()))
            .await?;
        check(CURRENT, true).await?;
        check(
            Embedder {
                model: "other",
                ..CURRENT
            },
            false,
        )
        .await?;
        check(
            Embedder {
                width: 3,
                ..CURRENT
            },
            false,
        )
        .await?;
        store.remember("a", "another orchid").await?;
        check(CURRENT, false).await
    }
}
