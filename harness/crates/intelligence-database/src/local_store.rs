//! SQLite queries for local jobs, conversations, and budgets.
use sea_orm::sea_query::{Expr, Func, OnConflict, Query, SimpleExpr};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbErr, EntityTrait, IntoSimpleExpr, QueryFilter, QueryOrder,
    QuerySelect, Set,
};

pub mod jobs {
    use super::*;
    use crate::entities::work::{job_poll, jobs, run_groups};
    use jobs::Column as JobCol;
    use sea_orm::JoinType;
    use sea_orm::sea_query::{Alias, SelectStatement};

    pub async fn insert(
        db: &impl ConnectionTrait,
        id: &str,
        terms: String,
        deadline: f64,
        progress: f64,
    ) -> Result<(), DbErr> {
        jobs::Entity::insert(jobs::ActiveModel {
            id: Set(id.to_owned()),
            terms: Set(terms),
            state: Set("ready".into()),
            deadline: Set(Some(deadline)),
            progress: Set(Some(progress)),
            ..Default::default()
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn get(db: &impl ConnectionTrait, id: &str) -> Result<Option<jobs::Model>, DbErr> {
        jobs::Entity::find_by_id(id).one(db).await
    }

    pub async fn pending(db: &impl ConnectionTrait) -> Result<Vec<(String, String)>, DbErr> {
        jobs::Entity::find()
            .select_only()
            .columns([JobCol::Id, JobCol::Terms])
            .filter(JobCol::Acknowledged.eq(0))
            .order_by_asc(Expr::col((jobs::Entity, Alias::new("rowid"))))
            .into_tuple::<(String, String)>()
            .all(db)
            .await
    }

    pub async fn control(
        db: &impl ConnectionTrait,
        id: &str,
        previous: (i64, &str),
        state: &str,
        acknowledge: bool,
        progress: Option<f64>,
    ) -> Result<bool, DbErr> {
        let mut update = jobs::Entity::update_many()
            .col_expr(JobCol::State, Expr::value(state))
            .col_expr(
                JobCol::Generation,
                Expr::col(JobCol::Generation).add(i64::from(!acknowledge)),
            )
            .col_expr(JobCol::Acknowledged, Expr::value(i32::from(acknowledge)))
            .filter(JobCol::Id.eq(id))
            .filter(JobCol::Generation.eq(previous.0))
            .filter(JobCol::State.eq(previous.1));
        if let Some(progress) = progress {
            update = update.col_expr(JobCol::Progress, Expr::value(progress));
        }
        Ok(update.exec(db).await?.rows_affected == 1)
    }

    pub async fn expire(db: &impl ConnectionTrait, id: &str) -> Result<(), DbErr> {
        jobs::Entity::update_many()
            .col_expr(JobCol::State, Expr::value("expired"))
            .col_expr(JobCol::Generation, Expr::col(JobCol::Generation).add(1))
            .filter(JobCol::Id.eq(id))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn checkpoint(
        db: &impl ConnectionTrait,
        id: &str,
        progress: f64,
        result: Option<(&str, String)>,
    ) -> Result<(), DbErr> {
        let mut update = jobs::Entity::update_many()
            .col_expr(JobCol::Progress, Expr::value(progress))
            .filter(JobCol::Id.eq(id));
        if let Some((state, statuses)) = result {
            update = update
                .col_expr(JobCol::State, Expr::value(state))
                .col_expr(JobCol::Statuses, Expr::value(statuses));
        }
        update.exec(db).await?;
        Ok(())
    }

    pub async fn group_matches(
        db: &impl ConnectionTrait,
        id: &str,
        terms: &str,
    ) -> Result<bool, DbErr> {
        Ok(run_groups::Entity::find_by_id(id)
            .filter(run_groups::Column::Terms.eq(terms))
            .filter(run_groups::Column::Cancelled.eq(0))
            .one(db)
            .await?
            .is_some())
    }

    pub async fn insert_group(
        db: &impl ConnectionTrait,
        id: &str,
        terms: &str,
    ) -> Result<(), DbErr> {
        run_groups::Entity::insert(run_groups::ActiveModel {
            id: Set(id.to_owned()),
            terms: Set(terms.to_owned()),
            ..Default::default()
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn cancel_group(
        db: &impl ConnectionTrait,
        id: &str,
        terms: &str,
    ) -> Result<bool, DbErr> {
        Ok(run_groups::Entity::update_many()
            .col_expr(run_groups::Column::Cancelled, Expr::value(1))
            .filter(run_groups::Column::Id.eq(id))
            .filter(run_groups::Column::Terms.eq(terms))
            .exec(db)
            .await?
            .rows_affected
            > 0)
    }

    pub async fn group_exists(db: &impl ConnectionTrait, id: &str) -> Result<bool, DbErr> {
        Ok(run_groups::Entity::find_by_id(id).one(db).await?.is_some())
    }

    pub async fn poll_order(db: &impl ConnectionTrait) -> Result<Vec<jobs::Model>, DbErr> {
        use job_poll::Column as PollCol;

        let mut select = jobs::Entity::find()
            .filter(JobCol::Acknowledged.eq(0))
            .filter(JobCol::State.ne("completed"))
            .order_by_asc(Expr::expr(Func::coalesce([
                Expr::col((job_poll::Entity, PollCol::Due)).into(),
                Expr::value(0),
            ])))
            .order_by_asc(Expr::col((jobs::Entity, Alias::new("rowid"))));
        let query: &mut SelectStatement = sea_orm::QueryTrait::query(&mut select);
        query.join(
            JoinType::LeftJoin,
            job_poll::Entity,
            Expr::col((jobs::Entity, JobCol::Id))
                .equals((job_poll::Entity, PollCol::Id))
                .and(
                    Expr::col((jobs::Entity, JobCol::Generation))
                        .equals((job_poll::Entity, PollCol::Generation)),
                ),
        );
        select.all(db).await
    }

    pub async fn poll_status(
        db: &impl ConnectionTrait,
        id: &str,
        generation: i64,
    ) -> Result<Option<(Option<f64>, i64, Option<String>)>, DbErr> {
        use job_poll::Column as Col;

        job_poll::Entity::find_by_id(id)
            .select_only()
            .columns([Col::Due, Col::Failures, Col::Error])
            .filter(Col::Generation.eq(generation))
            .into_tuple::<(Option<f64>, i64, Option<String>)>()
            .one(db)
            .await
    }

    pub async fn record_poll(
        db: &impl ConnectionTrait,
        id: &str,
        generation: i64,
        due: Option<f64>,
        failures: i64,
        error: Option<&str>,
    ) -> Result<(), DbErr> {
        use job_poll::Column as Col;

        let current_job = Query::select()
            .columns([JobCol::Id, JobCol::Generation])
            .exprs([Expr::value(due), Expr::value(failures), Expr::value(error)])
            .from(jobs::Entity)
            .and_where(JobCol::Id.eq(id))
            .and_where(JobCol::Generation.eq(generation))
            .and_where(JobCol::Acknowledged.eq(0))
            .to_owned();
        let insert = Query::insert()
            .into_table(job_poll::Entity)
            .columns([
                Col::Id,
                Col::Generation,
                Col::Due,
                Col::Failures,
                Col::Error,
            ])
            .select_from(current_job)
            .map_err(|err| DbErr::Custom(err.to_string()))?
            .on_conflict(
                OnConflict::column(Col::Id)
                    .update_columns([Col::Generation, Col::Due, Col::Failures, Col::Error])
                    .to_owned(),
            )
            .to_owned();
        db.execute(db.get_database_backend().build(&insert)).await?;
        Ok(())
    }
}

pub mod conversations {
    use super::*;
    use crate::entities::work::{conversation_resets, conversation_timers, turns};
    use conversation_timers::Column as TimerCol;
    use sea_orm::Select;
    use sea_orm::sea_query::Alias;
    use turns::Column as TurnCol;

    fn pending() -> SimpleExpr {
        TurnCol::State.is_in(["queued", "active"])
    }

    pub fn ordered_turns(session: &str) -> Select<turns::Entity> {
        turns::Entity::find()
            .filter(TurnCol::Session.eq(session))
            .order_by_asc(TurnCol::Position)
    }

    pub async fn timer(
        db: &impl ConnectionTrait,
        run: &str,
    ) -> Result<Option<conversation_timers::Model>, DbErr> {
        conversation_timers::Entity::find_by_id(run).one(db).await
    }

    pub async fn turn(db: &impl ConnectionTrait, run: &str) -> Result<Option<turns::Model>, DbErr> {
        turns::Entity::find()
            .filter(TurnCol::Run.eq(run))
            .one(db)
            .await
    }

    pub async fn insert_timer(
        db: &impl ConnectionTrait,
        run: &str,
        session: &str,
        operation: &str,
        input: &str,
        due: i64,
    ) -> Result<(), DbErr> {
        conversation_timers::Entity::insert(conversation_timers::ActiveModel {
            run: Set(run.to_owned()),
            session: Set(session.to_owned()),
            operation: Set(operation.to_owned()),
            input: Set(input.to_owned()),
            due: Set(due),
            state: Set("scheduled".into()),
        })
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn insert_turn(
        db: &impl ConnectionTrait,
        run: &str,
        session: &str,
        operation: &str,
        input: &str,
        policy: &str,
    ) -> Result<(), DbErr> {
        turns::Entity::insert(turns::ActiveModel {
            session: Set(session.to_owned()),
            operation: Set(operation.to_owned()),
            input: Set(input.to_owned()),
            policy: Set(policy.to_owned()),
            run: Set(run.to_owned()),
            state: Set("queued".into()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
        Ok(())
    }

    pub async fn next_turn(
        db: &impl ConnectionTrait,
        session: &str,
    ) -> Result<Option<turns::Model>, DbErr> {
        ordered_turns(session).filter(pending()).one(db).await
    }

    pub async fn wake(
        db: &sea_orm::DatabaseTransaction,
        now: i64,
        limit: u64,
    ) -> Result<Vec<String>, DbErr> {
        let scheduled = Query::select()
            .columns([
                TimerCol::Session,
                TimerCol::Operation,
                TimerCol::Input,
                TimerCol::Run,
            ])
            .exprs([Expr::value("queue"), Expr::value("queued")])
            .from(conversation_timers::Entity)
            .and_where(TimerCol::State.eq("scheduled"))
            .and_where(TimerCol::Due.lte(now))
            .order_by(TimerCol::Due, sea_orm::Order::Asc)
            .order_by(Alias::new("rowid"), sea_orm::Order::Asc)
            .limit(limit)
            .to_owned();
        let insert = Query::insert()
            .into_table(turns::Entity)
            .columns([
                TurnCol::Session,
                TurnCol::Operation,
                TurnCol::Input,
                TurnCol::Run,
                TurnCol::Policy,
                TurnCol::State,
            ])
            .select_from(scheduled)
            .map_err(|err| DbErr::Custom(err.to_string()))?
            .returning_col(TurnCol::Run)
            .to_owned();
        let rows = db
            .query_all(db.get_database_backend().build(&insert))
            .await?;
        let runs = rows
            .iter()
            .map(|row| row.try_get_by_index::<String>(0))
            .collect::<Result<Vec<_>, _>>()?;
        if !runs.is_empty() {
            conversation_timers::Entity::update_many()
                .col_expr(TimerCol::State, Expr::value("placed"))
                .filter(TimerCol::Run.is_in(runs.iter().map(String::as_str)))
                .exec(db)
                .await?;
        }
        Ok(runs)
    }

    pub async fn ready_sessions(db: &impl ConnectionTrait) -> Result<Vec<String>, DbErr> {
        turns::Entity::find()
            .select_only()
            .column(TurnCol::Session)
            .filter(pending())
            .group_by(TurnCol::Session)
            .order_by_asc(Expr::expr(Func::min(Expr::col(TurnCol::Position))))
            .into_tuple::<String>()
            .all(db)
            .await
    }

    pub async fn withdraw(
        db: &sea_orm::DatabaseTransaction,
        session: &str,
        operation: &str,
    ) -> Result<bool, DbErr> {
        let timer = conversation_timers::Entity::update_many()
            .col_expr(TimerCol::State, Expr::value("withdrawn"))
            .filter(TimerCol::Session.eq(session))
            .filter(TimerCol::Operation.eq(operation))
            .filter(TimerCol::State.eq("scheduled"))
            .exec(db)
            .await?;
        if timer.rows_affected > 0 {
            return Ok(true);
        }
        let turn = turns::Entity::update_many()
            .col_expr(TurnCol::State, Expr::value("withdrawn"))
            .filter(TurnCol::Session.eq(session))
            .filter(TurnCol::Operation.eq(operation))
            .filter(TurnCol::State.eq("queued"))
            .exec(db)
            .await?;
        Ok(turn.rows_affected > 0)
    }

    pub async fn reset(
        db: &impl ConnectionTrait,
        session: &str,
        through: i64,
    ) -> Result<bool, DbErr> {
        use conversation_resets::Column as ResetCol;
        let last = Query::select()
            .expr(Func::max(Expr::col(TurnCol::Position)))
            .from(turns::Entity)
            .and_where(TurnCol::Session.eq(session))
            .to_owned();
        let pending_turn = Query::select()
            .column(TurnCol::Position)
            .from(turns::Entity)
            .and_where(TurnCol::Session.eq(session))
            .and_where(pending())
            .to_owned();
        let pending_timer = Query::select()
            .column(TimerCol::Run)
            .from(conversation_timers::Entity)
            .and_where(TimerCol::Session.eq(session))
            .and_where(TimerCol::State.eq("scheduled"))
            .to_owned();
        let checkpoint = Query::select()
            .exprs([Expr::value(session), Expr::value(through)])
            .and_where(Expr::val(through).in_subquery(last))
            .and_where(Expr::exists(pending_turn).not())
            .and_where(Expr::exists(pending_timer).not())
            .to_owned();
        let insert = Query::insert()
            .into_table(conversation_resets::Entity)
            .columns([ResetCol::Session, ResetCol::Through])
            .select_from(checkpoint)
            .map_err(|err| DbErr::Custom(err.to_string()))?
            .on_conflict(
                OnConflict::column(ResetCol::Session)
                    .update_column(ResetCol::Through)
                    .to_owned(),
            )
            .to_owned();
        Ok(db
            .execute(db.get_database_backend().build(&insert))
            .await?
            .rows_affected()
            == 1)
    }

    fn after_reset(session: &str) -> SimpleExpr {
        use conversation_resets::Column as ResetCol;
        let reset = Query::select()
            .column(ResetCol::Through)
            .from(conversation_resets::Entity)
            .and_where(ResetCol::Session.eq(session))
            .to_owned();
        Expr::col(TurnCol::Position).gt(Func::coalesce([
            SimpleExpr::SubQuery(
                None,
                Box::new(sea_orm::sea_query::SubQueryStatement::SelectStatement(
                    reset,
                )),
            ),
            Expr::value(0),
        ]))
    }

    pub async fn history(
        db: &impl ConnectionTrait,
        session: &str,
        after: i64,
        limit: u64,
        search: &str,
    ) -> Result<Vec<turns::Model>, DbErr> {
        let contains = |text: SimpleExpr| {
            Expr::expr(Func::cust(Alias::new("instr")).args([text, Expr::value(search)])).gt(0)
        };
        ordered_turns(session)
            .filter(TurnCol::Position.gt(after))
            .filter(after_reset(session))
            .filter(contains(Expr::col(TurnCol::Input).into()).or(contains(
                Func::coalesce([Expr::col(TurnCol::Answer).into(), Expr::value("")]).into(),
            )))
            .limit(limit)
            .all(db)
            .await
    }

    pub async fn context(
        db: &impl ConnectionTrait,
        session: &str,
    ) -> Result<Vec<(String, Option<String>)>, DbErr> {
        turns::Entity::find()
            .select_only()
            .columns([TurnCol::Input, TurnCol::Answer])
            .filter(TurnCol::Session.eq(session))
            .filter(TurnCol::State.eq("completed"))
            .filter(after_reset(session))
            .order_by_desc(TurnCol::Position)
            .limit(20)
            .into_tuple::<(String, Option<String>)>()
            .all(db)
            .await
    }

    pub async fn activate(db: &impl ConnectionTrait, run: &str, goal: &str) -> Result<(), DbErr> {
        turns::Entity::update_many()
            .col_expr(TurnCol::State, Expr::value("active"))
            .col_expr(TurnCol::Goal, Expr::value(goal))
            .filter(TurnCol::Run.eq(run))
            .exec(db)
            .await?;
        Ok(())
    }

    pub async fn finish(
        db: &impl ConnectionTrait,
        run: &str,
        state: &str,
        answer: Option<&str>,
    ) -> Result<(), DbErr> {
        turns::Entity::update_many()
            .col_expr(TurnCol::State, Expr::value(state))
            .col_expr(TurnCol::Answer, Expr::value(answer))
            .filter(TurnCol::Run.eq(run))
            .filter(TurnCol::State.eq("active"))
            .exec(db)
            .await?;
        Ok(())
    }
}

pub mod budget {
    use super::*;
    use crate::entities::{
        operator::{goal_runs, goals, review_charges},
        work::charges,
    };
    use sea_orm::sea_query::{SelectStatement, SqliteQueryBuilder};
    use sea_orm::{DatabaseTransaction, JoinType};
    use sea_orm_migration::SchemaManager;

    #[derive(Clone, Copy)]
    pub enum Ledger {
        Run,
        Review,
    }

    fn total(actual: impl IntoSimpleExpr, reserved: impl IntoSimpleExpr) -> SimpleExpr {
        let charge = Func::coalesce([actual.into_simple_expr(), reserved.into_simple_expr()]);
        Func::coalesce([Func::sum(charge).into(), Expr::cust("0")]).into()
    }

    fn goal_spend_query(goal: &str) -> SelectStatement {
        use charges::Column as ChargeCol;
        use goal_runs::Column as RunCol;
        Query::select()
            .expr(total(
                Expr::col((charges::Entity, ChargeCol::Actual)),
                Expr::col((charges::Entity, ChargeCol::Reserved)),
            ))
            .from(charges::Entity)
            .join(
                JoinType::InnerJoin,
                goal_runs::Entity,
                Expr::col((charges::Entity, ChargeCol::Run))
                    .equals((goal_runs::Entity, RunCol::Run)),
            )
            .and_where(RunCol::Goal.eq(goal))
            .to_owned()
    }

    pub async fn goal_spend(db: &impl ConnectionTrait, goal: &str) -> Result<i64, DbErr> {
        spend(db, &goal_spend_query(goal)).await
    }

    pub async fn goal_spend_on_connection(
        db: &mut sqlx::SqliteConnection,
        goal: &str,
    ) -> Result<i64, sqlx::Error> {
        // SeaORM can wrap a SQLite pool, but this public API borrows an existing
        // connection that may have an open transaction and uncommitted charges.
        let (sql, _) = goal_spend_query(goal).build(SqliteQueryBuilder);
        sqlx::query_scalar(&sql).bind(goal).fetch_one(db).await
    }

    pub async fn run_goal(
        db: &DatabaseTransaction,
        run: &str,
    ) -> Result<Option<(String, i64, String)>, DbErr> {
        if !SchemaManager::new(db).has_table("goal_runs").await? {
            return Ok(None);
        }
        use goal_runs::Column as RunCol;
        use goals::Column as GoalCol;
        let select = Query::select()
            .column((goal_runs::Entity, RunCol::Goal))
            .columns([
                (goals::Entity, GoalCol::Cap),
                (goals::Entity, GoalCol::State),
            ])
            .from(goal_runs::Entity)
            .join(
                JoinType::InnerJoin,
                goals::Entity,
                Expr::col((goals::Entity, GoalCol::Id)).equals((goal_runs::Entity, RunCol::Goal)),
            )
            .and_where(RunCol::Run.eq(run))
            .to_owned();
        db.query_one(db.get_database_backend().build(&select))
            .await?
            .as_ref()
            .map(|row| row.try_get_many_by_index())
            .transpose()
    }

    async fn spend(db: &impl ConnectionTrait, select: &SelectStatement) -> Result<i64, DbErr> {
        db.query_one(db.get_database_backend().build(select))
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Charge total not found".into()))?
            .try_get_by_index(0)
    }

    impl Ledger {
        pub async fn daily_spend(self, db: &impl ConnectionTrait, day: i64) -> Result<i64, DbErr> {
            let mut select = Query::select();
            match self {
                Self::Run => {
                    use charges::Column as Col;
                    select
                        .expr(total(Expr::col(Col::Actual), Expr::col(Col::Reserved)))
                        .from(charges::Entity)
                        .and_where(Col::Day.eq(day));
                }
                Self::Review => {
                    use review_charges::Column as Col;
                    select
                        .expr(total(Expr::col(Col::Actual), Expr::col(Col::Reserved)))
                        .from(review_charges::Entity)
                        .and_where(Col::Day.eq(day));
                }
            }
            spend(db, &select).await
        }

        pub async fn reserve(
            self,
            db: &impl ConnectionTrait,
            run: &str,
            version: i64,
            day: i64,
            reserved: i64,
        ) -> Result<bool, DbErr> {
            let conflict = OnConflict::new().do_nothing().to_owned();
            let rows = match self {
                Self::Run => {
                    charges::Entity::insert(charges::ActiveModel {
                        run: Set(run.to_owned()),
                        version: Set(version),
                        day: Set(Some(day)),
                        reserved: Set(Some(reserved)),
                        actual: Set(None),
                    })
                    .on_conflict(conflict)
                    .exec_without_returning(db)
                    .await?
                }
                Self::Review => {
                    review_charges::Entity::insert(review_charges::ActiveModel {
                        run: Set(run.to_owned()),
                        version: Set(version),
                        day: Set(Some(day)),
                        reserved: Set(Some(reserved)),
                        actual: Set(None),
                    })
                    .on_conflict(conflict)
                    .exec_without_returning(db)
                    .await?
                }
            };
            Ok(rows == 1)
        }

        pub async fn settle(
            self,
            db: &impl ConnectionTrait,
            run: &str,
            version: i64,
            actual: i64,
        ) -> Result<(), DbErr> {
            match self {
                Self::Run => {
                    use charges::Column as Col;
                    charges::Entity::update_many()
                        .col_expr(Col::Actual, Expr::value(actual))
                        .filter(Col::Run.eq(run))
                        .filter(Col::Version.eq(version))
                        .filter(Col::Actual.is_null())
                        .exec(db)
                        .await?;
                }
                Self::Review => {
                    use review_charges::Column as Col;
                    review_charges::Entity::update_many()
                        .col_expr(Col::Actual, Expr::value(actual))
                        .filter(Col::Run.eq(run))
                        .filter(Col::Version.eq(version))
                        .filter(Col::Actual.is_null())
                        .exec(db)
                        .await?;
                }
            }
            Ok(())
        }
    }
}
