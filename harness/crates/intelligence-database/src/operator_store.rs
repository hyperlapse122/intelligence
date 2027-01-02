//! Persistence for operator receipts and route-scoped schedules.
use crate::entities::{
    operator::{
        operator_approvals, receipt_reviews, receipts, schedule_reviews, schedule_routes, schedules,
    },
    work::owner,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait,
    IntoActiveModel, JoinType, QueryFilter, QueryOrder, QuerySelect, QueryTrait, Select, Set,
    TransactionTrait,
    sea_query::{Alias, Expr, ExprTrait, Func, OnConflict, SimpleExpr, SubQueryStatement},
};

pub struct ReceiptStore(pub DatabaseConnection);

impl ReceiptStore {
    pub async fn register(
        &self,
        approval: operator_approvals::Model,
        run_id: &str,
        version: i64,
    ) -> Result<(), DbErr> {
        let tx = self.0.begin().await?;
        receipts::Entity::insert(receipts::ActiveModel {
            key: Set(approval.key.clone()),
            run_id: Set(Some(run_id.into())),
            version: Set(Some(version)),
            output: Set(None),
        })
        .exec_without_returning(&tx)
        .await?;
        operator_approvals::Entity::insert(approval.into_active_model())
            .exec_without_returning(&tx)
            .await?;
        tx.commit().await
    }

    pub async fn record(
        &self,
        key: &str,
        output: &str,
        reviewer: Option<&str>,
    ) -> Result<bool, DbErr> {
        use receipts::Column as C;
        let tx = self.0.begin().await?;
        let result = receipts::Entity::update_many()
            .col_expr(C::Output, Expr::value(output))
            .filter(C::Key.eq(key))
            .filter(C::Output.is_null())
            .exec(&tx)
            .await?;
        if result.rows_affected != 1 {
            tx.rollback().await?;
            return Ok(false);
        }
        if let Some(reviewer) = reviewer {
            use receipt_reviews::Column as C;
            // SQLite supplies the audit timestamp inside the settlement transaction.
            let mut insert = sea_orm::sea_query::Query::insert();
            insert
                .into_table(receipt_reviews::Entity)
                .columns([C::Key, C::Reviewer, C::Recorded])
                .values_panic([
                    Expr::value(key),
                    Expr::value(reviewer),
                    Func::cust(Alias::new("unixepoch")).into(),
                ]);
            tx.execute(sea_orm::DbBackend::Sqlite.build(&insert))
                .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn find(
        &self,
        key: &str,
        tenant: &str,
        tool: &str,
        run_id: &str,
        version: i64,
    ) -> Result<Option<(String, Option<String>)>, DbErr> {
        use operator_approvals::Column as A;
        use receipts::Column as R;
        Ok(receipts::Entity::find_by_id(key)
            .join(
                JoinType::InnerJoin,
                receipts::Entity::belongs_to(operator_approvals::Entity)
                    .from(R::Key)
                    .to(A::Key)
                    .into(),
            )
            .select_only()
            .column(A::Principal)
            .column(R::Output)
            .filter(A::Tenant.eq(tenant))
            .filter(A::Tool.eq(tool))
            .filter(R::RunId.eq(run_id))
            .filter(R::Version.eq(version))
            .into_tuple::<(Option<String>, Option<String>)>()
            .one(&self.0)
            .await?
            .and_then(|(principal, output)| principal.map(|principal| (principal, output))))
    }
}

pub struct ScheduleStore {
    db: DatabaseConnection,
    tenant: String,
    principal: String,
    endpoint: String,
    route: String,
}

impl ScheduleStore {
    pub async fn open(
        db: DatabaseConnection,
        tenant: &str,
        principal: &str,
        endpoint: &str,
        route: &str,
    ) -> Result<Option<Self>, DbErr> {
        let tx = db.begin().await?;
        owner::Entity::insert(owner::ActiveModel {
            id: Set(1),
            tenant: Set(tenant.into()),
        })
        .on_conflict(
            OnConflict::column(owner::Column::Id)
                .do_nothing()
                .to_owned(),
        )
        .do_nothing()
        .exec_without_returning(&tx)
        .await?;
        let owner = owner::Entity::find_by_id(1)
            .one(&tx)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound("Missing schedule owner".into()))?;
        if owner.tenant != tenant {
            tx.rollback().await?;
            return Ok(None);
        }
        tx.commit().await?;
        Ok(Some(Self {
            db,
            tenant: tenant.into(),
            principal: principal.into(),
            endpoint: endpoint.into(),
            route: route.into(),
        }))
    }

    pub fn route(&self) -> &str {
        &self.route
    }

    pub fn matches_runner(&self, tenant: &str, endpoint: &str, route: &str) -> bool {
        tenant == self.tenant && endpoint == self.endpoint && route == self.route
    }

    pub async fn propose(
        &self,
        id: &str,
        goal: &str,
        interval: i64,
        due: i64,
        expires: i64,
    ) -> Result<(), DbErr> {
        let tx = self.db.begin().await?;
        schedules::Entity::insert(schedules::ActiveModel {
            id: Set(id.into()),
            goal: Set(goal.into()),
            interval: Set(interval),
            due: Set(due),
            active: Set(None),
        })
        .exec_without_returning(&tx)
        .await?;
        schedule_routes::Entity::insert(schedule_routes::ActiveModel {
            id: Set(id.into()),
            alias: Set(self.route.clone()),
        })
        .exec_without_returning(&tx)
        .await?;
        schedule_reviews::Entity::insert(schedule_reviews::ActiveModel {
            id: Set(id.into()),
            tenant: Set(self.tenant.clone()),
            principal: Set(self.principal.clone()),
            endpoint: Set(self.endpoint.clone()),
            goal: Set(goal.into()),
            interval: Set(interval),
            first_due: Set(due),
            expires: Set(expires),
            decision: Set("pending".into()),
        })
        .exec_without_returning(&tx)
        .await?;
        tx.commit().await
    }

    fn review_scope(&self) -> Condition {
        use schedule_reviews::Column as R;
        use schedule_routes::Column as A;
        let route = schedule_routes::Entity::find()
            .select_only()
            .column(A::Alias)
            .filter(
                Expr::col((schedule_routes::Entity, A::Id))
                    .equals((schedule_reviews::Entity, R::Id)),
            )
            .into_query();
        let route = SimpleExpr::SubQuery(None, Box::new(SubQueryStatement::SelectStatement(route)));
        Condition::all()
            .add(R::Tenant.eq(&self.tenant))
            .add(R::Principal.eq(&self.principal))
            .add(R::Endpoint.eq(&self.endpoint))
            .add(Func::coalesce([route, Expr::value("default")]).eq(&self.route))
    }

    pub async fn review(&self, id: &str) -> Result<Option<schedule_reviews::Model>, DbErr> {
        schedule_reviews::Entity::find_by_id(id)
            .filter(self.review_scope())
            .one(&self.db)
            .await
    }

    pub async fn decide(
        &self,
        review: &schedule_reviews::Model,
        approve: bool,
    ) -> Result<bool, DbErr> {
        use schedule_reviews::Column as C;
        if review.decision != "pending" && (approve || review.decision != "approved") {
            return Ok(false);
        }
        let result = schedule_reviews::Entity::update_many()
            .col_expr(
                C::Decision,
                Expr::value(if approve { "approved" } else { "revoked" }),
            )
            .filter(self.review_scope())
            .filter(C::Id.eq(&review.id))
            .filter(C::Goal.eq(&review.goal))
            .filter(C::Interval.eq(review.interval))
            .filter(C::FirstDue.eq(review.first_due))
            .filter(C::Expires.eq(review.expires))
            .filter(C::Decision.eq(&review.decision))
            .exec(&self.db)
            .await?;
        Ok(result.rows_affected == 1)
    }

    fn approved_review(&self, now: i64) -> Select<schedule_reviews::Entity> {
        use schedule_reviews::Column as R;
        use schedules::Column as S;
        schedule_reviews::Entity::find()
            .select_only()
            .column(R::Id)
            .filter(Expr::col((schedule_reviews::Entity, R::Id)).equals((schedules::Entity, S::Id)))
            .filter(self.review_scope())
            .filter(R::Decision.eq("approved"))
            .filter(R::Expires.gt(now))
    }

    fn allowed_occurrences(&self, now: i64) -> Select<schedules::Entity> {
        use schedule_reviews::Column as R;
        use schedules::Column as S;
        let active = Expr::col((schedules::Entity, S::Active));
        let first_due = Expr::col((schedule_reviews::Entity, R::FirstDue));
        let interval = Expr::col((schedule_reviews::Entity, R::Interval));
        let review = self
            .approved_review(now)
            .filter(
                Expr::col((schedule_reviews::Entity, R::Goal)).equals((schedules::Entity, S::Goal)),
            )
            .filter(
                Expr::col((schedule_reviews::Entity, R::Interval))
                    .equals((schedules::Entity, S::Interval)),
            )
            .filter(active.clone().gte(first_due.clone()))
            .filter(ExprTrait::modulo(active.sub(first_due), interval).eq(0));
        schedules::Entity::find()
            .filter(S::Active.is_not_null())
            .filter(Expr::exists(review.into_query()))
    }

    pub async fn allowed(&self, id: &str, goal: &str, at: i64, now: i64) -> Result<bool, DbErr> {
        use schedules::Column as C;
        Ok(self
            .allowed_occurrences(now)
            .filter(C::Id.eq(id))
            .filter(C::Goal.eq(goal))
            .filter(C::Active.eq(at))
            .one(&self.db)
            .await?
            .is_some())
    }

    pub async fn due(&self, now: i64) -> Result<Vec<schedules::Model>, DbErr> {
        use schedules::Column as C;
        let tx = self.db.begin().await?;
        let due = Expr::col(C::Due);
        let interval = Expr::col(C::Interval);
        let latest = due.clone().add(
            Expr::expr(Expr::value(now))
                .sub(due)
                .div(interval.clone())
                .mul(interval),
        );
        schedules::Entity::update_many()
            .col_expr(C::Active, latest)
            .filter(C::Due.lte(now))
            .filter(C::Active.is_null())
            .filter(Expr::exists(self.approved_review(now).into_query()))
            .exec(&tx)
            .await?;
        let due = self
            .allowed_occurrences(now)
            .order_by_asc(C::Active)
            .order_by_asc(C::Id)
            .all(&tx)
            .await?;
        tx.commit().await?;
        Ok(due)
    }

    pub async fn finish(&self, id: &str, at: i64) -> Result<(), DbErr> {
        use schedules::Column as C;
        let review = schedule_reviews::Entity::find_by_id(id)
            .select_only()
            .column(schedule_reviews::Column::Id)
            .filter(self.review_scope());
        schedules::Entity::update_many()
            .col_expr(C::Due, Expr::col(C::Active).add(Expr::col(C::Interval)))
            .col_expr(C::Active, Expr::value(None::<i64>))
            .filter(C::Id.eq(id))
            .filter(C::Active.eq(at))
            .filter(Expr::exists(review.into_query()))
            .exec(&self.db)
            .await?;
        Ok(())
    }
}
