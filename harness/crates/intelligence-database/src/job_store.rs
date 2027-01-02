//! PostgreSQL persistence for detached jobs, conversations, and their budget ledger.

use crate::entities::{service::conversation_owner, work::*};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait, RuntimeErr, Set, Statement,
    TransactionTrait, TryGetable,
    sea_query::{CaseStatement, Expr, OnConflict, Query},
};
use sqlx::{PgConnection, PgPool, Postgres, pool::PoolConnection};

fn statement(sql: &str, values: impl IntoIterator<Item = sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

async fn scalar<T: TryGetable>(db: &impl ConnectionTrait, stmt: Statement) -> Result<T, DbErr> {
    db.query_one(stmt)
        .await?
        .ok_or_else(|| DbErr::Query(RuntimeErr::SqlxError(sqlx::Error::RowNotFound)))?
        .try_get_by_index(0)
}

pub fn sqlx_error(error: DbErr) -> sqlx::Error {
    match error {
        DbErr::Conn(RuntimeErr::SqlxError(error))
        | DbErr::Exec(RuntimeErr::SqlxError(error))
        | DbErr::Query(RuntimeErr::SqlxError(error)) => error,
        other => sqlx::Error::Protocol(other.to_string()),
    }
}

pub async fn begin(db: &impl TransactionTrait) -> Result<DatabaseTransaction, DbErr> {
    let tx = db.begin().await?;
    tx.execute_unprepared("SELECT pg_advisory_xact_lock(84691,1)")
        .await?;
    Ok(tx)
}

pub async fn now(db: &impl ConnectionTrait) -> Result<f64, DbErr> {
    scalar(
        db,
        statement("SELECT extract(epoch from now())::double precision", []),
    )
    .await
}

pub async fn day(db: &impl ConnectionTrait) -> Result<i64, DbErr> {
    scalar(
        db,
        statement("SELECT floor(extract(epoch from now())/86400)::bigint", []),
    )
    .await
}

pub async fn configure_session(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    use sqlx::Executor;
    conn.execute("SET search_path TO agent_jobs").await?;
    conn.execute("SET lock_timeout='10s'").await?;
    Ok(())
}

pub mod budget {
    use super::*;

    // These optional relations can be supplied by an operator deployment.
    pub async fn goal_limit(
        db: &DatabaseTransaction,
        run: &str,
    ) -> Result<Option<(i64, String, i64)>, DbErr> {
        let present: bool = scalar(
            db,
            statement(
                "SELECT to_regclass('goal_runs') IS NOT NULL AND to_regclass('goals') IS NOT NULL",
                [],
            ),
        )
        .await?;
        if !present {
            return Ok(None);
        }
        let row = db.query_one(statement(
            "SELECT goals.id,goals.cap,goals.state FROM goal_runs JOIN goals ON goals.id=goal_runs.goal WHERE goal_runs.run=$1",
            [run.into()],
        )).await?;
        let Some(row) = row else { return Ok(None) };
        let goal: String = row.try_get("", "id")?;
        let used = scalar(db, statement(
            "SELECT coalesce(sum(coalesce(charges.actual,charges.reserved)),0)::bigint FROM charges JOIN goal_runs USING(run) WHERE goal_runs.goal=$1",
            [goal.into()],
        )).await?;
        Ok(Some((
            row.try_get("", "cap")?,
            row.try_get("", "state")?,
            used,
        )))
    }

    pub async fn reserved(
        db: &DatabaseTransaction,
        run: &str,
        version: i64,
    ) -> Result<bool, DbErr> {
        Ok(charges::Entity::find_by_id((run.to_owned(), version))
            .one(db)
            .await?
            .is_some())
    }

    pub async fn spent(db: &DatabaseTransaction, day: i64) -> Result<i64, DbErr> {
        use charges::{Column as C, Entity};
        let query = Query::select()
            .expr(Expr::cust(
                "coalesce(sum(coalesce(actual,reserved)),0)::bigint",
            ))
            .from(Entity)
            .and_where(C::Day.eq(day))
            .to_owned();
        scalar(db, DbBackend::Postgres.build(&query)).await
    }

    pub async fn reserve(
        db: &DatabaseTransaction,
        run: &str,
        version: i64,
        day: i64,
        amount: i64,
    ) -> Result<(), DbErr> {
        charges::Entity::insert(charges::ActiveModel {
            run: Set(run.into()),
            version: Set(version),
            day: Set(Some(day)),
            reserved: Set(Some(amount)),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn settle(
        db: &impl ConnectionTrait,
        run: &str,
        version: i64,
        actual: i64,
    ) -> Result<bool, DbErr> {
        use charges::{Column as C, Entity};
        let result = Entity::update_many()
            .col_expr(C::Actual, Expr::value(actual))
            .filter(C::Run.eq(run))
            .filter(C::Version.eq(version))
            .filter(C::Actual.is_null())
            .exec(db)
            .await?;
        Ok(result.rows_affected == 1)
    }
}

pub async fn record_history(
    db: &impl TransactionTrait,
    run: &str,
    version: i64,
    status: String,
    tokens: i64,
    messages: Vec<(i64, String)>,
) -> Result<(), DbErr> {
    let tx = db.begin().await?;
    let at = scalar(
        &tx,
        statement("SELECT floor(extract(epoch from now()))::bigint", []),
    )
    .await?;
    history::Entity::insert(history::ActiveModel {
        run: Set(run.into()),
        version: Set(version),
        status: Set(Some(status)),
        tokens: Set(Some(tokens)),
        at: Set(Some(at)),
    })
    .on_conflict_do_nothing()
    .exec_without_returning(&tx)
    .await?;

    // Keep each bulk insert below PostgreSQL's bind parameter limit.
    for batch in messages.chunks(16_000) {
        messages::Entity::insert_many(batch.iter().map(|(position, entry)| {
            messages::ActiveModel {
                run: Set(run.into()),
                position: Set(*position),
                message: Set(Some(entry.clone())),
            }
        }))
        .on_conflict_do_nothing()
        .exec_without_returning(&tx)
        .await?;
    }
    tx.commit().await
}

pub mod detached {
    use super::*;
    use jobs::{Column as C, Entity};

    pub async fn submit(
        db: &impl ConnectionTrait,
        key: &str,
        terms: &str,
        timeout: f64,
    ) -> Result<(), DbErr> {
        let insert = Query::insert()
            .into_table(Entity)
            .columns([C::Id, C::Terms, C::State, C::Deadline, C::Progress])
            .values_panic([
                Expr::value(key),
                Expr::value(terms),
                Expr::value("ready"),
                Expr::cust_with_values("extract(epoch from now()) + $1", [timeout]),
                Expr::cust("extract(epoch from now())"),
            ])
            .on_conflict(OnConflict::new().do_nothing().to_owned())
            .to_owned();
        db.execute(DbBackend::Postgres.build(&insert)).await?;
        Ok(())
    }

    pub async fn find(db: &impl ConnectionTrait, key: &str) -> Result<Option<jobs::Model>, DbErr> {
        Entity::find_by_id(key).one(db).await
    }

    pub async fn lock(db: &DatabaseTransaction, key: &str) -> Result<Option<jobs::Model>, DbErr> {
        Entity::find_by_id(key).lock_exclusive().one(db).await
    }

    pub async fn transition(
        db: &DatabaseTransaction,
        key: &str,
        state: &str,
        resume: bool,
    ) -> Result<(), DbErr> {
        let mut query = Entity::update_many()
            .col_expr(C::State, Expr::value(state))
            .col_expr(C::Generation, Expr::col(C::Generation).add(1))
            .filter(C::Id.eq(key));
        if resume {
            query = query.col_expr(C::Progress, Expr::cust("extract(epoch from now())"));
        }
        query.exec(db).await?;
        Ok(())
    }

    pub async fn acknowledge_completed(db: &DatabaseTransaction, key: &str) -> Result<(), DbErr> {
        Entity::update_many()
            .col_expr(C::Acknowledged, Expr::value(1))
            .filter(C::Id.eq(key))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn register_group(
        db: &DatabaseTransaction,
        group: &str,
        terms: &str,
    ) -> Result<bool, DbErr> {
        run_groups::Entity::insert(run_groups::ActiveModel {
            id: Set(group.into()),
            terms: Set(terms.into()),
            ..Default::default()
        })
        .on_conflict_do_nothing()
        .exec_without_returning(db)
        .await?;
        let row = run_groups::Entity::find_by_id(group)
            .lock_exclusive()
            .one(db)
            .await?
            .ok_or_else(|| DbErr::Query(RuntimeErr::SqlxError(sqlx::Error::RowNotFound)))?;
        Ok(row.cancelled == 0 && row.terms == terms)
    }

    pub async fn progress(db: &DatabaseTransaction, key: &str, now: f64) -> Result<(), DbErr> {
        Entity::update_many()
            .col_expr(C::Progress, Expr::value(now))
            .filter(C::Id.eq(key))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn statuses(
        db: &DatabaseTransaction,
        key: &str,
        state: &str,
        statuses: String,
        now: f64,
    ) -> Result<(), DbErr> {
        let progress = CaseStatement::new()
            .case(C::Statuses.ne(&statuses), now)
            .finally(Expr::col(C::Progress));
        Entity::update_many()
            .col_expr(C::State, Expr::value(state))
            .col_expr(C::Progress, progress.into())
            .col_expr(C::Statuses, Expr::value(statuses))
            .filter(C::Id.eq(key))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn due(db: &impl ConnectionTrait) -> Result<Vec<(String, String)>, DbErr> {
        db.query_all(statement(r#"SELECT j.id,j.terms FROM jobs j LEFT JOIN job_poll p ON p.id=j.id AND p.generation=j.generation
            WHERE j.acknowledged=0 AND j.state IN ('ready','waiting','paused','cancelled','expired','failed')
            AND (j.state='paused' AND j.deadline<=extract(epoch FROM now()) OR
              j.state<>'paused' AND (
               j.state IN ('ready','waiting') AND (j.deadline<=extract(epoch FROM now()) OR j.progress+((j.terms::jsonb->>'idle')::bigint)<=extract(epoch FROM now()))
               OR p.id IS NULL OR p.due<=extract(epoch FROM now())))
            ORDER BY coalesce(p.due,0),j.rowid"#, []))
            .await?.into_iter().map(|row| Ok((row.try_get("", "id")?, row.try_get("", "terms")?))).collect()
    }
}

pub mod conversations {
    use super::*;
    use conversation_timers::{Column as Timer, Entity as Timers};
    use turns::{Column as Turn, Entity as Turns};

    pub async fn owner(
        db: &impl ConnectionTrait,
        endpoint: &str,
        route: &str,
    ) -> Result<conversation_owner::Model, DbErr> {
        conversation_owner::Entity::insert(conversation_owner::ActiveModel {
            id: Set(1),
            endpoint: Set(endpoint.into()),
            route: Set(route.into()),
            principal: Set(None),
        })
        .on_conflict_do_nothing()
        .exec_without_returning(db)
        .await?;
        conversation_owner::Entity::find_by_id(1)
            .one(db)
            .await?
            .ok_or_else(|| DbErr::Query(RuntimeErr::SqlxError(sqlx::Error::RowNotFound)))
    }

    pub async fn timer(
        db: &DatabaseTransaction,
        run: &str,
    ) -> Result<Option<conversation_timers::Model>, DbErr> {
        Timers::find_by_id(run).one(db).await
    }

    pub async fn turn(db: &DatabaseTransaction, run: &str) -> Result<Option<turns::Model>, DbErr> {
        Turns::find().filter(Turn::Run.eq(run)).one(db).await
    }

    pub async fn schedule(
        db: &DatabaseTransaction,
        session: &str,
        operation: &str,
        input: &str,
        run: &str,
        due: i64,
    ) -> Result<(), DbErr> {
        Timers::insert(conversation_timers::ActiveModel {
            run: Set(run.into()),
            session: Set(session.into()),
            operation: Set(operation.into()),
            input: Set(input.into()),
            due: Set(due),
            state: Set("scheduled".into()),
        })
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn busy(db: &DatabaseTransaction, session: &str) -> Result<bool, DbErr> {
        Ok(Turns::find()
            .filter(Turn::Session.eq(session))
            .filter(Turn::State.is_in(["queued", "active"]))
            .count(db)
            .await?
            != 0)
    }

    pub async fn enqueue(
        db: &DatabaseTransaction,
        session: &str,
        operation: &str,
        input: &str,
        run: &str,
        policy: &str,
    ) -> Result<(), DbErr> {
        Turns::insert(turns::ActiveModel {
            run: Set(run.into()),
            session: Set(session.into()),
            operation: Set(operation.into()),
            input: Set(input.into()),
            policy: Set(policy.into()),
            state: Set("queued".into()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn withdraw(
        db: &DatabaseTransaction,
        session: &str,
        operation: &str,
    ) -> Result<bool, DbErr> {
        let timer = Timers::update_many()
            .col_expr(Timer::State, Expr::value("withdrawn"))
            .filter(Timer::Session.eq(session))
            .filter(Timer::Operation.eq(operation))
            .filter(Timer::State.eq("scheduled"))
            .exec(db)
            .await?;
        if timer.rows_affected != 0 {
            return Ok(true);
        }
        let turn = Turns::update_many()
            .col_expr(Turn::State, Expr::value("withdrawn"))
            .filter(Turn::Session.eq(session))
            .filter(Turn::Operation.eq(operation))
            .filter(Turn::State.eq("queued"))
            .exec(db)
            .await?;
        Ok(turn.rows_affected != 0)
    }

    pub async fn reset(
        db: &DatabaseTransaction,
        session: &str,
        through: i64,
    ) -> Result<bool, DbErr> {
        let query = Turns::find()
            .select_only()
            .column_as(Turn::Position.max(), "last")
            .expr_as(
                Expr::cust("count(*) FILTER(WHERE state IN ('queued','active'))"),
                "busy",
            )
            .filter(Turn::Session.eq(session));
        let row = db
            .query_one(query.build(DbBackend::Postgres))
            .await?
            .ok_or_else(|| DbErr::Query(RuntimeErr::SqlxError(sqlx::Error::RowNotFound)))?;
        let pending = Timers::find()
            .filter(Timer::Session.eq(session))
            .filter(Timer::State.eq("scheduled"))
            .count(db)
            .await?
            != 0;
        if pending
            || row.try_get::<Option<i64>>("", "last")? != Some(through)
            || row.try_get::<i64>("", "busy")? != 0
        {
            return Ok(false);
        }
        use conversation_resets::{ActiveModel, Column as Reset, Entity as Resets};
        Resets::insert(ActiveModel {
            session: Set(session.into()),
            through: Set(through),
        })
        .on_conflict(
            OnConflict::column(Reset::Session)
                .update_column(Reset::Through)
                .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
        Ok(true)
    }

    pub async fn history(
        db: &impl ConnectionTrait,
        session: &str,
        after: i64,
        limit: u64,
        search: &str,
    ) -> Result<Vec<turns::Model>, DbErr> {
        Turns::find()
            .filter(Turn::Session.eq(session))
            .filter(Turn::Position.gt(after))
            .filter(Expr::cust_with_values(
                "position > coalesce((SELECT through FROM conversation_resets WHERE session=$1),0)",
                [session],
            ))
            .filter(Expr::cust_with_values(
                "(strpos(input,$1)>0 OR strpos(coalesce(answer,''),$1)>0 OR $1='')",
                [search],
            ))
            .order_by_asc(Turn::Position)
            .limit(limit)
            .all(db)
            .await
    }

    // The update and insert must share the row locks acquired by the head selection.
    pub async fn wake(db: &impl ConnectionTrait) -> Result<(), DbErr> {
        db.execute_unprepared(r#"WITH heads AS (
            SELECT t.run FROM conversation_timers t WHERE t.state='scheduled'
            AND t.due <= extract(epoch FROM statement_timestamp())
            AND NOT EXISTS (SELECT FROM conversation_timers e WHERE e.session=t.session AND e.state='scheduled'
                AND (e.due,e.seq)<(t.due,t.seq))
            ORDER BY t.due,t.seq LIMIT 100 FOR UPDATE OF t SKIP LOCKED
            ), placed AS (UPDATE conversation_timers t SET state='placed' FROM heads h
            WHERE t.run=h.run RETURNING t.session,t.operation,t.input,t.run)
            INSERT INTO turns(session,operation,input,run,policy,state)
            SELECT session,operation,input,run,'queue','queued' FROM placed"#).await?;
        Ok(())
    }

    pub async fn sessions(db: &impl ConnectionTrait) -> Result<Vec<String>, DbErr> {
        Turns::find()
            .select_only()
            .column(Turn::Session)
            .filter(Turn::State.is_in(["queued", "active"]))
            .group_by(Turn::Session)
            .order_by_asc(Turn::Position.min())
            .into_tuple::<String>()
            .all(db)
            .await
    }
}

/// A session lock lives on exactly one physical PostgreSQL connection. SeaORM's
/// pool API cannot execute against a caller's checked-out connection.
pub mod session {
    use super::*;
    use sqlx::Acquire;

    #[derive(Clone, Copy)]
    pub enum Lock {
        Job,
        Conversation,
    }

    impl Lock {
        fn seed(self) -> i64 {
            match self {
                Self::Job => 0,
                Self::Conversation => 1,
            }
        }
    }

    pub async fn try_lock(
        pool: &PgPool,
        lock: Lock,
        key: &str,
    ) -> Result<Option<PoolConnection<Postgres>>, sqlx::Error> {
        struct Pending(Option<PoolConnection<Postgres>>);
        impl Drop for Pending {
            fn drop(&mut self) {
                // Cancellation can arrive after PostgreSQL has acquired the lock.
                if let Some(conn) = &mut self.0 {
                    conn.close_on_drop();
                }
            }
        }
        let mut pending = Pending(Some(pool.acquire().await?));
        let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1,$2))")
            .bind(key)
            .bind(lock.seed())
            .fetch_one(&mut **pending.0.as_mut().expect("acquired connection"))
            .await?;
        let mut conn = pending.0.take().expect("acquired connection");
        if got {
            conn.close_on_drop();
            return Ok(Some(conn));
        }
        Ok(None)
    }

    pub async fn unlock(conn: &mut PgConnection, lock: Lock, key: &str) -> Result<(), sqlx::Error> {
        sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1,$2))")
            .bind(key)
            .bind(lock.seed())
            .execute(conn)
            .await?;
        Ok(())
    }

    pub async fn check(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
        use sqlx::Executor;
        conn.execute("SELECT 1").await?;
        Ok(())
    }

    /// The new generation with the state and the saved statuses of the job.
    pub async fn claim(
        conn: &mut PgConnection,
        key: &str,
    ) -> Result<(i64, String, Option<String>), sqlx::Error> {
        let mut tx = conn.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(84691,1)")
            .execute(&mut *tx)
            .await?;
        let claimed = sqlx::query_as::<_, (i64, String, Option<String>)>(
            "UPDATE jobs SET generation=generation+1 WHERE id=$1 RETURNING generation,state,statuses",
        )
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE job_poll SET generation=$1 WHERE id=$2 AND generation=$3")
            .bind(claimed.0)
            .bind(key)
            .bind(claimed.0 - 1)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(claimed)
    }

    pub async fn poll(
        conn: &mut PgConnection,
        key: &str,
        generation: i64,
        failed: bool,
        error: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(r#"INSERT INTO job_poll(id,generation,due,failures,error)
            SELECT j.id,j.generation,
                CASE WHEN j.state='completed' OR (j.state IN ('cancelled','expired','failed') AND NOT $3) THEN NULL
                     ELSE extract(epoch FROM now()) + CASE WHEN $3 THEN LEAST(300,5 * power(2,LEAST(6,coalesce(p.failures,0)))) ELSE 5 END END,
                CASE WHEN $3 THEN coalesce(p.failures,0)+1 ELSE 0 END,
                CASE WHEN $3 THEN $4::text ELSE NULL END
            FROM jobs j LEFT JOIN job_poll p ON p.id=j.id AND p.generation=j.generation
            WHERE j.id=$1 AND j.generation=$2 AND j.acknowledged=0
            ON CONFLICT(id) DO UPDATE SET generation=excluded.generation,due=excluded.due,
                failures=excluded.failures,error=excluded.error"#)
            .bind(key).bind(generation).bind(failed).bind(error).execute(conn).await?;
        Ok(())
    }

    pub async fn acknowledge(
        conn: &mut PgConnection,
        key: &str,
        generation: i64,
    ) -> Result<bool, sqlx::Error> {
        let result = sqlx::query("UPDATE jobs SET acknowledged=1 WHERE id=$1 AND generation=$2")
            .bind(key)
            .bind(generation)
            .execute(conn)
            .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn cancel_group(
        conn: &mut PgConnection,
        group: &str,
        terms: &str,
    ) -> Result<bool, sqlx::Error> {
        let result = sqlx::query("UPDATE run_groups SET cancelled=1 WHERE id=$1 AND terms=$2")
            .bind(group)
            .bind(terms)
            .execute(conn)
            .await?;
        Ok(result.rows_affected() != 0)
    }

    pub async fn group_exists(conn: &mut PgConnection, group: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM run_groups WHERE id=$1)")
            .bind(group)
            .fetch_one(conn)
            .await
    }

    pub async fn head(
        conn: &mut PgConnection,
        session: &str,
    ) -> Result<Option<(String, String, Option<String>)>, sqlx::Error> {
        sqlx::query_as("SELECT run,input,goal FROM turns WHERE session=$1 AND state IN ('queued','active') ORDER BY position LIMIT 1")
            .bind(session).fetch_optional(conn).await
    }

    pub async fn completed_context(
        conn: &mut PgConnection,
        session: &str,
    ) -> Result<Vec<(String, String)>, sqlx::Error> {
        sqlx::query_as("SELECT input,answer FROM turns WHERE session=$1 AND state='completed' AND position>coalesce((SELECT through FROM conversation_resets WHERE session=$1),0) ORDER BY position DESC LIMIT 20")
            .bind(session).fetch_all(conn).await
    }

    pub async fn activate(
        conn: &mut PgConnection,
        run: &str,
        goal: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE turns SET goal=$1,state='active' WHERE run=$2 AND state='queued'")
            .bind(goal)
            .bind(run)
            .execute(conn)
            .await?;
        Ok(())
    }

    pub async fn finish(
        conn: &mut PgConnection,
        run: &str,
        state: &str,
        answer: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE turns SET state=$1,answer=$2 WHERE run=$3 AND state='active'")
            .bind(state)
            .bind(answer)
            .bind(run)
            .execute(conn)
            .await?;
        Ok(())
    }
}
