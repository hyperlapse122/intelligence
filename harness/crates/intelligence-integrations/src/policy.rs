//! Re-read grants and learning pins at issue and immediately before dispatch.
use super::*;
use crate::oauth::OAuthToken;
pub struct Policy<F> {
    tenant: String,
    secret: Vec<u8>,
    load: F,
}
pub struct Review<'a> {
    pub principal: &'a str,
    pub endpoint: &'a str,
    pub run_id: &'a str,
    pub reviewed: &'a V,
    pub config: &'a V,
    pub credentials: &'a [(&'a str, &'a OAuthToken)],
}
impl<F: Fn() -> Result<V>> Policy<F> {
    pub fn new(tenant: &str, secret: &[u8], load: F) -> Result<Self> {
        ensure!(!tenant.trim().is_empty() && secret.len() >= 32);
        Ok(Self {
            tenant: tenant.into(),
            secret: secret.into(),
            load,
        })
    }
    pub fn check_grant(&self, principal: &str, tool: &str) -> Result<(u64, V)> {
        let rules = (self.load)()?;
        ensure!(
            !principal.trim().is_empty()
                && rules.as_object().is_some_and(|o| o.len() == 3)
                && rules["tenant"] == self.tenant
                && !string(&rules["version"])?.trim().is_empty()
        );
        let seconds = rules["grants"][principal][tool]
            .as_u64()
            .context("no grant")?;
        ensure!((1..=86400).contains(&seconds));
        Ok((seconds, rules))
    }
    async fn binding(&self, r: &Review<'_>) -> Result<(u64, V)> {
        let run = &r.reviewed["run"];
        ensure!(r.config["tenant"] == self.tenant && run["status"] == "Approval");
        let tool = string(&run["pending"][0]["name"])?;
        let (ttl, rules) = self.check_grant(r.principal, tool)?;
        if let Some(servers) = r.config["mcp"].as_object() {
            ensure!(servers.values().all(|s| s.get("oauth_token").is_none()));
        }
        let mut config = r.config.clone();
        for (name, token) in r.credentials {
            let server = &config["mcp"][*name];
            ensure!(server.get("oauth_token").is_none() && server.get("token_env").is_none());
            token.authorization_header(server)?;
            config["mcp"][*name]["oauth_token"] =
                json!({"mcp_oauth_binding":token.approval_binding(&self.secret)});
        }
        let mut effective = config.clone();
        if matches!(tool, "skill_list" | "skill_read") && config.get("learning").is_some() {
            let dir = std::path::Path::new(string(&config["learning"]["directory"])?);
            ensure!(dir.is_absolute());
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(dir.join("learning.sqlite3"))
                .read_only(true);
            use intelligence_database::{
                entities::learning::{activations, learning_owner, proposals},
                orm::{
                    ColumnTrait, EntityTrait, JoinType, QueryFilter, QuerySelect, QueryTrait,
                    RelationTrait, TransactionTrait,
                },
                sqlite_connection,
            };
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await?;
            let db = sqlite_connection(&pool).begin().await?;
            let owner = learning_owner::Entity::find_by_id(1)
                .one(&db)
                .await?
                .context("Missing learning journal owner")?;
            ensure!(owner.tenant == self.tenant);
            let latest = activations::Entity::find()
                .select_only()
                .column_as(activations::Column::Revision.max(), "latest")
                .group_by(activations::Column::Name)
                .into_query();
            let rows = activations::Entity::find()
                .join(JoinType::InnerJoin, activations::Relation::Proposal.def())
                .select_only()
                .columns([proposals::Column::Name, proposals::Column::Digest])
                .filter(activations::Column::Revision.in_subquery(latest))
                .filter(proposals::Column::Status.eq("approved"))
                .into_tuple::<(String, String)>()
                .all(&db)
                .await?;
            db.commit().await?;
            if effective.get("skills").is_none() {
                effective["skills"] = json!({});
            }
            ensure!(effective["skills"].is_object());
            for (name, digest) in rows {
                ensure!(
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                );
                effective["skills"][name] = json!({"path":dir.join("versions").join(&digest).join("SKILL.md"),"sha256":digest});
            }
        }
        Ok((
            ttl,
            json!({"principal":r.principal,"endpoint":r.endpoint,"run":r.run_id,"reviewed":r.reviewed,"config":config,"rules":rules,"effective":effective}),
        ))
    }
    fn signature(&self, binding: &V, issued: u64, expires: u64) -> String {
        sign(
            &self.secret,
            &encode(&json!(["external-approval-v1", binding, issued, expires])),
        )
    }
    pub async fn issue(&self, r: &Review<'_>) -> Result<V> {
        let (ttl, b) = self.binding(r).await?;
        let issued = now()?.as_secs();
        let expires = issued + ttl;
        Ok(json!({"issued":issued,"expires":expires,"signature":self.signature(&b,issued,expires)}))
    }
    pub async fn verify(&self, approval: &V, r: &Review<'_>) -> Result<(V, V)> {
        ensure!(approval.as_object().is_some_and(|o| o.len() == 3));
        let issued = approval["issued"].as_u64().context("invalid issue time")?;
        let expires = approval["expires"].as_u64().context("invalid expiry")?;
        let (ttl, mut b) = self.binding(r).await?;
        ensure!(
            expires.checked_sub(issued) == Some(ttl)
                && same(
                    &self.signature(&b, issued, expires),
                    string(&approval["signature"])?
                )
                && (issued..expires).contains(&now()?.as_secs()),
            "expired or unauthorized approval"
        );
        let mut effective = b["effective"].take();
        for (name, _) in r.credentials {
            effective["mcp"][*name]
                .as_object_mut()
                .context("invalid MCP server")?
                .remove("oauth_token");
        }
        Ok((effective, b["reviewed"]["run"]["pending"][0].take()))
    }
}
