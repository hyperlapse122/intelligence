//! SQLite compare-and-swap transitions keep a claimed effect pending through restarts.
use super::*;
use intelligence_database::{
    entities::operator::js_programs as program,
    orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set, sea_query::Expr},
    sqlite_connection,
};
use sqlx::SqlitePool;

pub struct Programs {
    db: DatabaseConnection,
    tenant: String,
    tools: V,
    config: V,
    binding: String,
}
impl Programs {
    pub async fn new(db: SqlitePool, tenant: &str, config: V, tools: V) -> Result<Self> {
        let fields = tools.as_object().context("expected tool map")?;
        ensure!(
            !tenant.is_empty()
                && config.is_object()
                && (1..=64).contains(&fields.len())
                && fields.iter().all(|(k, v)| identifier(k, 64)
                    && v.as_str().is_some_and(|s| s.chars().count() <= 256))
        );
        intelligence_database::sqlite(&db).await?;
        let binding = hex::encode(Sha256::digest(encode(&json!(["node-v1", config, tools]))));
        Ok(Self {
            db: sqlite_connection(&db),
            tenant: tenant.into(),
            tools,
            config,
            binding,
        })
    }
    pub async fn start(&self, key: &str, source: &str) -> Result<()> {
        ensure!(identifier(key, 64) && !source.trim().is_empty() && source.len() <= 4096);
        program::Entity::insert(program::ActiveModel {
            tenant: Set(self.tenant.clone()),
            id: Set(key.into()),
            source: Set(source.into()),
            binding: Set(self.binding.clone()),
            history: Set("[]".into()),
            pending: Set(None),
        })
        .exec_without_returning(&self.db)
        .await?;
        Ok(())
    }
    async fn load(&self, key: &str) -> Result<program::Model> {
        let row = program::Entity::find_by_id((self.tenant.clone(), key.to_owned()))
            .one(&self.db)
            .await?
            .context("Unknown program")?;
        ensure!(
            row.binding == self.binding,
            "runtime or tool binding changed"
        );
        Ok(row)
    }
    async fn update(&self, old: &program::Model, history: &str, pending: Option<&V>) -> Result<()> {
        use program::Column as C;
        let pending_matches = match &old.pending {
            Some(value) => C::Pending.eq(value),
            None => C::Pending.is_null(),
        };
        let count = program::Entity::update_many()
            .col_expr(C::History, Expr::value(history))
            .col_expr(C::Pending, Expr::value(pending.map(encode)))
            .filter(C::Tenant.eq(&self.tenant))
            .filter(C::Id.eq(&old.id))
            .filter(C::Binding.eq(&self.binding))
            .filter(C::History.eq(&old.history))
            .filter(pending_matches)
            .exec(&self.db)
            .await?
            .rows_affected;
        ensure!(count == 1, "stale program");
        Ok(())
    }
    pub async fn advance(
        &self,
        key: &str,
        run: impl FnOnce(&V, &str, &str) -> Result<String>,
    ) -> Result<V> {
        let row = self.load(key).await?;
        if let Some(raw) = &row.pending {
            return Ok(serde_json::from_str(raw)?);
        }
        let history: Vec<V> = serde_json::from_str(&row.history)?;
        let script = format!(
            r#"'use strict';
const tools = JSON.parse({});
const search = text => Object.keys(tools).filter(k => (k+" "+tools[k]).includes(text));
const history = JSON.parse({});
const result = (function(history, search) {{
{}
}})(history, search);
process.stdout.write(JSON.stringify(result));
"#,
            json!(encode(&self.tools)),
            json!(row.history),
            row.source
        );
        ensure!(script.len() <= 16384);
        let raw = run(&self.config, &script, key)?;
        ensure!(raw.len() <= 8192);
        let p: V = serde_json::from_str(&raw)?;
        let fields = p.as_object().context("invalid proposal")?;
        ensure!(encode(&p).len() <= 4096);
        if !(fields.len() == 1 && fields.contains_key("done")) {
            ensure!(
                fields.len() == 2
                    && self.tools.get(string(&p["tool"])?).is_some()
                    && p["args"].is_object()
                    && history.len() < 8,
                "invalid or exhausted proposal"
            )
        }
        let review = json!({"tenant":self.tenant,"id":key,"source":row.source,"binding":self.binding,"step":history.len(),"proposal":p});
        self.update(&row, &row.history, Some(&review)).await?;
        Ok(review)
    }
    async fn reviewed(&self, v: &V, claimed: bool) -> Result<program::Model> {
        let row = self.load(string(&v["id"])?).await?;
        ensure!(
            row.pending.as_deref() == Some(&encode(v))
                && v["proposal"].get("tool").is_some()
                && v.get("claim").is_some() == claimed,
            "stale review"
        );
        Ok(row)
    }
    pub async fn claim(&self, v: &V) -> Result<V> {
        let row = self.reviewed(v, false).await?;
        let mut claim = v.clone();
        claim["claim"] = json!(hex::encode(Sha256::digest(encode(v))));
        self.update(&row, &row.history, Some(&claim)).await?;
        Ok(claim)
    }
    pub async fn record(&self, v: &V, result: V) -> Result<()> {
        let row = self.reviewed(v, true).await?;
        let mut history: Vec<V> = serde_json::from_str(&row.history)?;
        let mut item = v["proposal"].clone();
        item["result"] = result;
        history.push(item);
        let updated = encode(&json!(history));
        ensure!(updated.len() <= 8192);
        self.update(&row, &updated, None).await
    }
}
