//! Queries for the SQLite workspace and file store.
use crate::entities::work::owner;
use sea_orm::sea_query::Expr;
use sea_orm::{
    DatabaseConnection, DatabaseTransaction, DbErr, EntityTrait, QueryFilter, TransactionTrait,
};

pub async fn begin_write(db: &DatabaseConnection) -> Result<DatabaseTransaction, DbErr> {
    let tx = db.begin().await?;
    // SeaORM starts a deferred SQLite transaction. Acquire the writer lock before
    // any reads, as BEGIN IMMEDIATE does, without updating any owner rows.
    owner::Entity::update_many()
        .col_expr(owner::Column::Id, Expr::col(owner::Column::Id).into())
        .filter(Expr::value(false))
        .exec(&tx)
        .await?;
    Ok(tx)
}

pub mod files {
    use crate::entities::files::{file_batches, file_reviews, file_versions};
    use sea_orm::sea_query::OnConflict;
    use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter, QueryOrder, Set};

    pub async fn latest(
        db: &impl ConnectionTrait,
        path: &str,
    ) -> Result<(i64, Option<String>), DbErr> {
        Ok(file_versions::Entity::find()
            .filter(file_versions::Column::Path.eq(path))
            .order_by_desc(file_versions::Column::Revision)
            .one(db)
            .await?
            .map_or((0, None), |row| (row.revision, row.value)))
    }

    pub async fn checkpoint(
        db: &impl ConnectionTrait,
        path: &str,
        revision: i64,
    ) -> Result<Option<String>, DbErr> {
        Ok(
            file_versions::Entity::find_by_id((path.to_owned(), revision))
                .one(db)
                .await?
                .and_then(|row| row.value),
        )
    }

    pub async fn version_by_operation(
        db: &impl ConnectionTrait,
        operation: &str,
    ) -> Result<Option<file_versions::Model>, DbErr> {
        file_versions::Entity::find()
            .filter(file_versions::Column::Operation.eq(operation))
            .one(db)
            .await
    }

    pub async fn append_version(
        db: &impl ConnectionTrait,
        path: &str,
        revision: i64,
        value: Option<&str>,
        operation: &str,
        digest: &str,
    ) -> Result<(), DbErr> {
        file_versions::Entity::insert(file_versions::ActiveModel {
            path: Set(path.to_owned()),
            revision: Set(revision),
            value: Set(value.map(str::to_owned)),
            operation: Set(operation.to_owned()),
            digest: Set(digest.to_owned()),
        })
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn review(db: &impl ConnectionTrait, id: &str) -> Result<String, DbErr> {
        let row = file_reviews::Entity::find_by_id(id)
            .one(db)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("File review not found".into()))?;
        Ok(row.record)
    }

    pub async fn insert_review(
        db: &impl ConnectionTrait,
        id: &str,
        record: String,
    ) -> Result<(), DbErr> {
        file_reviews::Entity::insert(file_reviews::ActiveModel {
            id: Set(id.to_owned()),
            record: Set(record),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn batch(
        db: &impl ConnectionTrait,
        operation: &str,
    ) -> Result<Option<file_batches::Model>, DbErr> {
        file_batches::Entity::find_by_id(operation).one(db).await
    }

    pub async fn insert_batch(
        db: &impl ConnectionTrait,
        operation: &str,
        review: &str,
        result: String,
    ) -> Result<(), DbErr> {
        file_batches::Entity::insert(file_batches::ActiveModel {
            operation: Set(operation.to_owned()),
            review: Set(review.to_owned()),
            result: Set(result),
        })
        .exec_without_returning(db)
        .await?;
        Ok(())
    }
}

pub mod goals {
    use crate::entities::operator::{goal_runs, goals};
    use crate::entities::work::charges;
    use sea_orm::sea_query::{Expr, Func, OnConflict, Query};
    use sea_orm::{
        ColumnTrait, ConnectionTrait, DatabaseTransaction, DbErr, EntityTrait, JoinType,
        QueryFilter, Set,
    };

    pub async fn get(db: &impl ConnectionTrait, id: &str) -> Result<goals::Model, DbErr> {
        goals::Entity::find_by_id(id)
            .one(db)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Goal not found".into()))
    }

    pub async fn insert(
        db: &impl ConnectionTrait,
        id: &str,
        terms: String,
        cap: i64,
    ) -> Result<(), DbErr> {
        goals::Entity::insert(goals::ActiveModel {
            id: Set(id.to_owned()),
            terms: Set(terms),
            cap: Set(cap),
            state: Set("ready".into()),
            attempt: Set(0),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn cancel(db: &impl ConnectionTrait, id: &str) -> Result<(), DbErr> {
        goals::Entity::update_many()
            .col_expr(goals::Column::State, Expr::value("cancelled"))
            .filter(goals::Column::Id.eq(id))
            .filter(goals::Column::State.is_in(["ready", "active"]))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn spent(db: &impl ConnectionTrait, id: &str) -> Result<i64, DbErr> {
        let charge = Func::coalesce([
            Expr::col((charges::Entity, charges::Column::Actual)).into(),
            Expr::col((charges::Entity, charges::Column::Reserved)).into(),
        ]);
        let query = Query::select()
            .expr(Func::coalesce([Func::sum(charge).into(), Expr::value(0)]))
            .from(charges::Entity)
            .join(
                JoinType::InnerJoin,
                goal_runs::Entity,
                Expr::col((charges::Entity, charges::Column::Run))
                    .equals((goal_runs::Entity, goal_runs::Column::Run)),
            )
            .and_where(goal_runs::Column::Goal.eq(id))
            .to_owned();
        let row = db
            .query_one(db.get_database_backend().build(&query))
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Goal charge total not found".into()))?;
        row.try_get_by_index(0)
    }

    pub async fn attempt(
        db: &impl ConnectionTrait,
        id: &str,
        number: i64,
    ) -> Result<goal_runs::Model, DbErr> {
        goal_runs::Entity::find()
            .filter(goal_runs::Column::Goal.eq(id))
            .filter(goal_runs::Column::Attempt.eq(number))
            .one(db)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Goal attempt not found".into()))
    }

    pub async fn start_attempt(
        db: &DatabaseTransaction,
        id: &str,
        number: i64,
        run: &str,
        prompt: &str,
    ) -> Result<(), DbErr> {
        goal_runs::Entity::insert(goal_runs::ActiveModel {
            run: Set(run.to_owned()),
            goal: Set(id.to_owned()),
            attempt: Set(number),
            prompt: Set(prompt.to_owned()),
            checks: Set(None),
        })
        .exec_without_returning(db)
        .await?;
        goals::Entity::update_many()
            .col_expr(goals::Column::State, Expr::value("active"))
            .col_expr(goals::Column::Attempt, Expr::value(number))
            .filter(goals::Column::Id.eq(id))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn exhaust(db: &impl ConnectionTrait, id: &str) -> Result<(), DbErr> {
        goals::Entity::update_many()
            .col_expr(goals::Column::State, Expr::value("exhausted"))
            .filter(goals::Column::Id.eq(id))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn finish_attempt(
        db: &DatabaseTransaction,
        id: &str,
        number: i64,
        checks: String,
        state: &str,
    ) -> Result<bool, DbErr> {
        let settled = goal_runs::Entity::update_many()
            .col_expr(goal_runs::Column::Checks, Expr::value(checks))
            .filter(goal_runs::Column::Goal.eq(id))
            .filter(goal_runs::Column::Attempt.eq(number))
            .filter(goal_runs::Column::Checks.is_null())
            .exec(db)
            .await?;
        if settled.rows_affected != 1 {
            return Ok(false);
        }
        goals::Entity::update_many()
            .col_expr(goals::Column::State, Expr::value(state))
            .filter(goals::Column::Id.eq(id))
            .filter(goals::Column::State.eq("active"))
            .filter(goals::Column::Attempt.eq(number))
            .exec(db)
            .await?;
        Ok(true)
    }
}

pub mod workspace {
    use crate::entities::operator::{events, tasks};
    use crate::entities::work::{history, messages, owner};
    use sea_orm::sea_query::{Expr, Func, OnConflict, Query};
    use sea_orm::{
        ColumnTrait, ConnectionTrait, DatabaseTransaction, DbErr, EntityTrait, QueryFilter,
        QueryOrder, QuerySelect, Set,
    };

    pub async fn claim_owner(db: &DatabaseTransaction, tenant: &str) -> Result<String, DbErr> {
        owner::Entity::insert(owner::ActiveModel {
            id: Set(1),
            tenant: Set(tenant.to_owned()),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        let row = owner::Entity::find_by_id(1)
            .one(db)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Workspace owner not found".into()))?;
        Ok(row.tenant)
    }

    pub async fn record_history(
        db: &impl ConnectionTrait,
        run: &str,
        version: i64,
        status: String,
        tokens: i64,
        at: i64,
    ) -> Result<(), DbErr> {
        history::Entity::insert(history::ActiveModel {
            run: Set(run.to_owned()),
            version: Set(version),
            status: Set(Some(status)),
            tokens: Set(Some(tokens)),
            at: Set(Some(at)),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn record_message(
        db: &impl ConnectionTrait,
        run: &str,
        position: i64,
        message: String,
    ) -> Result<(), DbErr> {
        messages::Entity::insert(messages::ActiveModel {
            run: Set(run.to_owned()),
            position: Set(position),
            message: Set(Some(message)),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn page_messages(
        db: &impl ConnectionTrait,
        run: &str,
        after: i64,
        limit: usize,
    ) -> Result<Vec<messages::Model>, DbErr> {
        messages::Entity::find()
            .filter(messages::Column::Run.eq(run))
            .filter(messages::Column::Position.gt(after))
            .order_by_asc(messages::Column::Position)
            .limit(limit as u64)
            .all(db)
            .await
    }

    pub async fn insert_event(
        db: &impl ConnectionTrait,
        source: &str,
        id: &str,
        goal: &str,
    ) -> Result<(), DbErr> {
        events::Entity::insert(events::ActiveModel {
            source: Set(source.to_owned()),
            id: Set(id.to_owned()),
            goal: Set(Some(goal.to_owned())),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn event(db: &impl ConnectionTrait, source: &str, id: &str) -> Result<String, DbErr> {
        let row = events::Entity::find_by_id((source.to_owned(), id.to_owned()))
            .one(db)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Event not found".into()))?;
        Ok(row.goal.unwrap_or_default())
    }

    pub async fn latest_tasks(
        db: &impl ConnectionTrait,
        run: &str,
    ) -> Result<Option<tasks::Model>, DbErr> {
        tasks::Entity::find()
            .filter(tasks::Column::Run.eq(run))
            .order_by_desc(tasks::Column::Revision)
            .one(db)
            .await
    }

    pub async fn replace_tasks(
        db: &impl ConnectionTrait,
        run: &str,
        revision: i64,
        next: i64,
        items: String,
    ) -> Result<bool, DbErr> {
        use tasks::Column as Col;
        let current = Query::select()
            .expr(Func::coalesce([
                Func::max(Expr::col(Col::Revision)).into(),
                Expr::value(0),
            ]))
            .from(tasks::Entity)
            .and_where(Col::Run.eq(run))
            .to_owned();
        let replacement = Query::select()
            .exprs([Expr::value(run), Expr::value(next), Expr::value(items)])
            .and_where(Expr::val(revision).in_subquery(current))
            .to_owned();
        let query = Query::insert()
            .into_table(tasks::Entity)
            .columns([Col::Run, Col::Revision, Col::Items])
            .select_from(replacement)
            .map_err(|err| DbErr::Custom(err.to_string()))?
            .to_owned();
        let result = db.execute(db.get_database_backend().build(&query)).await?;
        Ok(result.rows_affected() == 1)
    }
}
