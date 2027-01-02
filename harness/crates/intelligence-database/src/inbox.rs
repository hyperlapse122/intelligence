//! Immutable, bounded per-run log. Only the run checkpoint advances the cursor.
use crate::entities::inbox::{Column as C, Entity};
use sea_orm::{
    QueryOrder, QuerySelect,
    prelude::*,
    sea_query::{OnConflict, Query},
};

pub struct Inbox<'a, C> {
    pub(crate) db: &'a C,
    pub(crate) tenant: &'a str,
}
impl<T: ConnectionTrait> Inbox<'_, T> {
    pub async fn next(&self, id: &str, position: i64) -> Result<Option<String>, DbErr> {
        Ok(
            Entity::find_by_id((self.tenant.to_owned(), id.to_owned(), position))
                .one(self.db)
                .await?
                .map(|row| row.content),
        )
    }
    pub async fn enqueue(&self, id: &str, key: &str, text: &str) -> Result<Option<i64>, DbErr> {
        if !intelligence_core::space::valid_id(key) || text.trim().is_empty() || text.len() > 16384
        {
            return Ok(None);
        }
        // The composite key serializes competing appends without locking the run during inference.
        for _ in 0..=64 {
            let rows: Vec<(String, i64)> = Entity::find()
                .select_only()
                .columns([C::MessageId, C::Position])
                .filter(C::Tenant.eq(self.tenant))
                .filter(C::RunId.eq(id))
                .order_by_asc(C::Position)
                .into_tuple()
                .all(self.db)
                .await?;
            if let Some((_, pos)) = rows.iter().find(|(k, _)| k == key) {
                return Ok((self.next(id, *pos).await?.as_deref() == Some(text)).then_some(*pos));
            }
            if rows.len() >= 64 {
                return Ok(None);
            }
            let pos = rows.len() as i64;
            let q = Query::insert()
                .into_table(Entity)
                .columns([C::Tenant, C::RunId, C::Position, C::MessageId, C::Content])
                .values_panic([
                    self.tenant.into(),
                    id.into(),
                    pos.into(),
                    key.into(),
                    text.into(),
                ])
                .on_conflict(
                    OnConflict::columns([C::Tenant, C::RunId, C::Position])
                        .do_nothing()
                        .to_owned(),
                )
                .to_owned();
            if self
                .db
                .execute(self.db.get_database_backend().build(&q))
                .await?
                .rows_affected()
                == 1
            {
                return Ok(Some(pos));
            }
        }
        Ok(None)
    }
}
