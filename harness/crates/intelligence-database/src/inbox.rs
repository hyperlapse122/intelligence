//! Immutable, bounded per-run log. Only the run checkpoint advances the cursor.
use crate::{
    entities::{
        inbox::{Column as C, Entity},
        run,
    },
    runs::Runs,
    seal::Seal,
};
use sea_orm::{
    QueryOrder, QuerySelect,
    prelude::*,
    sea_query::{LockType, OnConflict, Query},
};

pub struct Inbox<'a, C> {
    pub(crate) db: &'a C,
    pub(crate) tenant: &'a str,
}
impl<T: ConnectionTrait> Inbox<'_, T> {
    /// The message at `position`. Without the right key it is an error, not an empty inbox.
    pub async fn next(
        &self,
        id: &str,
        position: i64,
        seal: Option<&Seal>,
    ) -> Result<Option<String>, DbErr> {
        let row = Entity::find_by_id((self.tenant.to_owned(), id.to_owned(), position))
            .one(self.db)
            .await?;
        let (Some(row), Some(seal)) = (&row, seal) else {
            return Ok(row.map(|row| row.content));
        };
        let place = [
            self.tenant,
            "inbox",
            id,
            &position.to_string(),
            &row.message_id,
        ];
        let text = seal.open(&place, &row.content);
        text.map(Some)
            .ok_or_else(|| DbErr::Custom("Message does not open".into()))
    }
    /// The position of the message, which keeps the run for its full time. `None` means that the run
    /// is over or that the message does not fit.
    pub async fn enqueue(
        &self,
        id: &str,
        key: &str,
        text: &str,
        seal: Option<&Seal>,
    ) -> Result<Option<i64>, DbErr> {
        if !intelligence_core::space::valid_id(key) || text.trim().is_empty() || text.len() > 16384
        {
            return Ok(None);
        }
        let runs = Runs::new(self.db, self.tenant);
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
                let same = self.next(id, *pos, seal).await?.as_deref() == Some(text);
                return Ok((same && runs.renew(id).await?).then_some(*pos));
            }
            if rows.len() >= 64 {
                return Ok(None);
            }
            let pos = rows.len() as i64;
            let content = match seal {
                Some(seal) => seal
                    .close(&[self.tenant, "inbox", id, &pos.to_string(), key], text)
                    .map_err(|error| DbErr::Custom(error.to_string()))?,
                None => text.into(),
            };
            // A delete waits for this lock, so that it also finds the message. SQLite needs none.
            let row = Query::select()
                .expr(Expr::val(self.tenant))
                .expr(Expr::val(id))
                .expr(Expr::cust(pos.to_string()))
                .expr(Expr::val(key))
                .expr(Expr::val(content))
                .from(run::Entity)
                .cond_where(runs.open(id))
                .lock(LockType::Update)
                .to_owned();
            let q = Query::insert()
                .into_table(Entity)
                .columns([C::Tenant, C::RunId, C::Position, C::MessageId, C::Content])
                .select_from(row)
                .map_err(|error| DbErr::Custom(error.to_string()))?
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
                return Ok(runs.renew(id).await?.then_some(pos));
            }
            if !runs.is_open(id).await? {
                return Ok(None);
            }
        }
        Ok(None)
    }
}
