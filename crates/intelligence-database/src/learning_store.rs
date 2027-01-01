//! SQLite persistence for skill proposals, activations, and completion reviews.
use crate::entities::{
    learning::{
        ProposalState, activations, learning_owner, proposal_sources, proposals, skill_reviews,
    },
    work::history,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbErr, EntityTrait, JoinType, QueryFilter,
    QueryOrder, QuerySelect, RelationTrait, Select, Set,
    sea_query::{Alias, Expr, OnConflict, Query},
};

pub async fn claim_owner(db: &DatabaseTransaction, tenant: &str) -> Result<String, DbErr> {
    learning_owner::Entity::insert(learning_owner::ActiveModel {
        singleton: Set(1),
        tenant: Set(tenant.to_owned()),
    })
    .on_conflict(OnConflict::new().do_nothing().to_owned())
    .exec_without_returning(db)
    .await?;
    let row = learning_owner::Entity::find_by_id(1)
        .one(db)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("Learning owner not found".into()))?;
    Ok(row.tenant)
}

pub async fn proposal(
    db: &DatabaseTransaction,
    id: &str,
) -> Result<Option<proposals::Model>, DbErr> {
    proposals::Entity::find_by_id(id).one(db).await
}

fn proposals_with_state() -> Select<proposals::Entity> {
    let view = Alias::new("proposal_state");
    let mut select = proposals::Entity::find().select_only();
    QuerySelect::query(&mut select).join(
        JoinType::InnerJoin,
        view.clone(),
        Expr::col((proposals::Entity, proposals::Column::Id)).equals((view, proposals::Column::Id)),
    );
    select
}

pub async fn proposal_with_state(
    db: &DatabaseTransaction,
    id: &str,
) -> Result<Option<proposals::Model>, DbErr> {
    use proposals::Column as Col;
    proposals_with_state()
        .columns([
            Col::Id,
            Col::Name,
            Col::Content,
            Col::Digest,
            Col::BaseContent,
            Col::BaseRevision,
        ])
        .expr_as(
            Expr::col((Alias::new("proposal_state"), Col::Status)),
            Col::Status,
        )
        .filter(Col::Id.eq(id))
        .one(db)
        .await
}

pub async fn list_proposals(
    db: &impl ConnectionTrait,
    status: &str,
) -> Result<Vec<ProposalState>, DbErr> {
    use proposals::Column as Col;
    let state = Expr::col((Alias::new("proposal_state"), Col::Status));
    proposals_with_state()
        .columns([Col::Id, Col::Name, Col::Digest, Col::BaseRevision])
        .expr_as(state.clone(), Col::Status)
        .filter(state.eq(status))
        .order_by_asc(Expr::col((proposals::Entity, Alias::new("rowid"))))
        .into_model()
        .all(db)
        .await
}

pub async fn insert_proposal(
    db: &DatabaseTransaction,
    id: &str,
    name: &str,
    content: &str,
    digest: String,
    base_content: &str,
    base_revision: i64,
) -> Result<(), DbErr> {
    proposals::Entity::insert(proposals::ActiveModel {
        id: Set(id.to_owned()),
        name: Set(name.to_owned()),
        content: Set(content.to_owned()),
        digest: Set(digest),
        base_content: Set(base_content.to_owned()),
        base_revision: Set(base_revision),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}

pub async fn update_proposal_status(
    db: &DatabaseTransaction,
    id: &str,
    status: &str,
) -> Result<(), DbErr> {
    proposals::Entity::update_many()
        .col_expr(proposals::Column::Status, Expr::value(status))
        .filter(proposals::Column::Id.eq(id))
        .exec(db)
        .await?;
    Ok(())
}

pub async fn sources(db: &DatabaseTransaction, id: &str) -> Result<Vec<String>, DbErr> {
    use proposal_sources::Column as Col;
    proposal_sources::Entity::find()
        .select_only()
        .column(Col::Source)
        .filter(Col::Draft.eq(id))
        .order_by_asc(Col::Source)
        .into_tuple()
        .all(db)
        .await
}

pub async fn insert_source(
    db: &DatabaseTransaction,
    draft: &str,
    source: String,
) -> Result<(), DbErr> {
    proposal_sources::Entity::insert(proposal_sources::ActiveModel {
        draft: Set(draft.to_owned()),
        source: Set(source),
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}

fn activations_for(name: &str) -> Select<activations::Entity> {
    activations::Entity::find()
        .filter(activations::Column::Name.eq(name))
        .order_by_desc(activations::Column::Revision)
}

pub async fn latest_activation(
    db: &DatabaseTransaction,
    name: &str,
) -> Result<Option<activations::Model>, DbErr> {
    activations_for(name).one(db).await
}

pub async fn activation_history(
    db: &impl ConnectionTrait,
    name: &str,
) -> Result<Vec<activations::Model>, DbErr> {
    activations_for(name).all(db).await
}

pub async fn insert_activation(
    db: &DatabaseTransaction,
    name: &str,
    proposal: Option<&str>,
) -> Result<i64, DbErr> {
    let result = activations::Entity::insert(activations::ActiveModel {
        name: Set(name.to_owned()),
        proposal: Set(proposal.map(str::to_owned)),
        ..Default::default()
    })
    .exec(db)
    .await?;
    Ok(result.last_insert_id)
}

pub async fn approved_pins(db: &impl ConnectionTrait) -> Result<Vec<(String, String)>, DbErr> {
    let latest_revisions = Query::select()
        .expr(activations::Column::Revision.max())
        .from(activations::Entity)
        .group_by_col(activations::Column::Name)
        .to_owned();
    activations::Entity::find()
        .select_only()
        .columns([proposals::Column::Name, proposals::Column::Digest])
        .join(JoinType::InnerJoin, activations::Relation::Proposal.def())
        .filter(activations::Column::Revision.in_subquery(latest_revisions))
        .filter(proposals::Column::Status.eq("approved"))
        .into_tuple()
        .all(db)
        .await
}

pub async fn latest_history(
    db: &impl ConnectionTrait,
    run: &str,
) -> Result<Option<(i64, Option<String>)>, DbErr> {
    use history::Column as Col;
    history::Entity::find()
        .select_only()
        .columns([Col::Version, Col::Status])
        .filter(Col::Run.eq(run))
        .order_by_desc(Col::Version)
        .into_tuple()
        .one(db)
        .await
}

pub async fn review(
    db: &impl ConnectionTrait,
    source: &str,
    skill: &str,
) -> Result<Option<skill_reviews::Model>, DbErr> {
    skill_reviews::Entity::find_by_id((source.to_owned(), skill.to_owned()))
        .one(db)
        .await
}

pub async fn insert_review(
    db: &impl ConnectionTrait,
    source: &str,
    skill: &str,
    operation: &str,
    revision: i64,
    base_digest: &str,
    suggestion: Option<&str>,
) -> Result<(), DbErr> {
    skill_reviews::Entity::insert(skill_reviews::ActiveModel {
        source: Set(source.to_owned()),
        skill: Set(skill.to_owned()),
        operation: Set(Some(operation.to_owned())),
        revision: Set(Some(revision)),
        base_digest: Set(Some(base_digest.to_owned())),
        suggestion: Set(suggestion.map(str::to_owned)),
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}
