//! Tenant-scoped access to the Worker state binding.
#[cfg(target_arch = "wasm32")]
mod proxy;
use crate::entities::cloud::{memory, runs};
#[cfg(target_arch = "wasm32")]
pub use proxy::connect;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
    sea_query::{Cond, Expr, OnConflict, Query},
};

/// Work that no request asks for needs an app that could still sign one. Any key of the app
/// counts, so that a key change does not leave accepted memory out of the index.
const APP_HAS_KEY: &str = "substr(tenant, 1, instr(tenant, '_') - 1) IN (SELECT app FROM app_keys)";

pub struct Store {
    db: DatabaseConnection,
    tenant: String,
}
pub enum Change<'a> {
    Claim,
    Edit(&'a str),
    Complete(&'a str),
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
    pub fn inbox(&self) -> crate::inbox::Inbox<'_, DatabaseConnection> {
        crate::inbox::Inbox {
            db: &self.db,
            tenant: &self.tenant,
        }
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
    pub async fn load(&self, id: &str) -> Result<Option<runs::Model>, DbErr> {
        runs::Entity::find_by_id((self.tenant.clone(), id.to_owned()))
            .one(&self.db)
            .await
    }
    pub async fn create(&self, id: &str, state: &str) -> Result<bool, DbErr> {
        use runs::Column::*;
        let q = Query::insert()
            .into_table(runs::Entity)
            .columns([Tenant, Id, State])
            .values_panic([self.tenant.clone().into(), id.into(), state.into()])
            .on_conflict(OnConflict::columns([Tenant, Id]).do_nothing().to_owned())
            .returning_col(Revision)
            .to_owned();
        Ok(self
            .db
            .query_one(DbBackend::Sqlite.build(&q))
            .await?
            .is_some())
    }
    pub async fn change(
        &self,
        id: &str,
        revision: u32,
        change: Change<'_>,
    ) -> Result<Option<u32>, DbErr> {
        use runs::Column::*;
        let mut q = Query::update();
        q.table(runs::Entity)
            .value(Revision, Expr::col(Revision).add(1))
            .and_where(Expr::col(Tenant).eq(&self.tenant[..]))
            .and_where(Expr::col(Id).eq(id))
            .and_where(Expr::col(Revision).eq(i64::from(revision)))
            .and_where(Expr::col(Revision).lt(i64::from(u32::MAX)))
            .returning_col(Revision);
        if !matches!(change, Change::Complete(_)) {
            q.cond_where(
                Cond::any()
                    .add(Expr::col(LeaseUntil).is_null())
                    .add(Expr::col(LeaseUntil).lte(Expr::cust("unixepoch()"))),
            );
        }
        match change {
            Change::Claim => {
                q.value(LeaseUntil, Expr::cust("unixepoch() + 600"));
            }
            Change::Edit(state) | Change::Complete(state) => {
                q.value(State, state).value(LeaseUntil, Option::<i64>::None);
            }
        }
        self.db
            .query_one(DbBackend::Sqlite.build(&q))
            .await?
            .map(|r| {
                u32::try_from(r.try_get::<i64>("", "revision")?)
                    .map_err(|_| DbErr::Type("Invalid revision".into()))
            })
            .transpose()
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
    async fn fresh_cloud_schema_preserves_tenant_keys_and_lease_fencing() -> Result<(), DbErr> {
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
        assert!(alice.create("id", "new").await?);
        assert!(!alice.create("id", "replace").await?);
        assert!(bob.load("id").await?.is_none());
        assert!(bob.create("id", "other").await?);
        assert_eq!(alice.change("id", 0, Change::Claim).await?, Some(1));
        assert_eq!(alice.change("id", 1, Change::Edit("early")).await?, None);
        assert_eq!(
            alice.change("id", 0, Change::Complete("stale")).await?,
            None
        );
        assert_eq!(
            alice.change("id", 1, Change::Complete("done")).await?,
            Some(2)
        );
        assert_eq!(bob.load("id").await?.unwrap().state, "other");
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
