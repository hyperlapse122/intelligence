//! The one gate for app requests on both hosts. Only this module can build an [`Access`].
use crate::entities::access::{app_keys, app_requests, apps};
use harness_protocol::{Call, MAX_LIFETIME_SECONDS, Token, public_key, space_id};
use intelligence_core::routing::Caller;
use sea_orm::{
    prelude::*,
    sea_query::{OnConflict, Query},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A used id outlives its token by this much, so that a replica with a slow clock refuses it too.
const KEEP_USED_SECONDS: u64 = 2 * MAX_LIFETIME_SECONDS;

/// What a host saves to continue the work of an accepted request later. It is no proof:
/// [`Registry::resume`] checks the key again each time.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Grant {
    app: String,
    key: String,
    space: String,
    routes: BTreeSet<String>,
}

/// An accepted caller.
#[derive(Clone, Debug)]
pub struct Access {
    grant: Grant,
    space: String,
    routes: BTreeSet<String>,
}

impl Access {
    /// A request may use a route that both its token and the registry allow.
    fn new(grant: Grant, allowed: &BTreeSet<String>) -> Result<Self, Denied> {
        Ok(Self {
            space: space_id(&grant.app, &grant.space).ok_or(Denied::Unauthorized)?,
            routes: grant.routes.intersection(allowed).cloned().collect(),
            grant,
        })
    }

    /// The name of the space in storage.
    pub fn space(&self) -> &str {
        &self.space
    }
    pub fn grant(&self) -> &Grant {
        &self.grant
    }
    pub fn caller(&self) -> Caller<'_> {
        Caller {
            space: &self.space,
            routes: &self.routes,
        }
    }
}

#[derive(Debug)]
pub enum Denied {
    /// The token is not genuine, not valid for this request, or used already.
    Unauthorized,
    /// The caller named another space than the token.
    Mismatch,
    Storage(DbErr),
}
impl From<DbErr> for Denied {
    fn from(error: DbErr) -> Self {
        Self::Storage(error)
    }
}

pub struct Registry<'a, C> {
    pub db: &'a C,
    /// The name of this deployment.
    pub environment: &'a str,
}

impl<C: ConnectionTrait> Registry<'_, C> {
    /// Accepts a request once. `owner` is the optional space header, which can only refuse.
    pub async fn admit(
        &self,
        authorization: &str,
        owner: Option<&[u8]>,
        call: &Call<'_>,
        now: u64,
    ) -> Result<Access, Denied> {
        let token = Token::parse(authorization).ok_or(Denied::Unauthorized)?;
        let (app, key_id) = token.signer();
        let key_id = key_id.to_owned();
        let (key, allowed) = self.registered(app, &key_id).await?;
        let claims = public_key(&key)
            .and_then(|key| token.verify(&key, self.environment, now, call))
            .ok_or(Denied::Unauthorized)?;
        let grant = Grant {
            app: claims.app,
            key: key_id,
            space: claims.space,
            routes: claims.routes,
        };
        let access = Access::new(grant, &allowed)?;
        if owner.is_some_and(|owner| owner != access.space.as_bytes()) {
            return Err(Denied::Mismatch);
        }
        // Before the work, not with it: a request that fails or loses its reply must not run
        // again either. The app reads the run and decides with a new token.
        self.consume(&access.grant.app, &claims.request, claims.expires, now)
            .await?;
        Ok(access)
    }

    /// Continues earlier work, if the key that started it is still registered.
    pub async fn resume(&self, grant: Grant) -> Result<Access, Denied> {
        let (_, allowed) = self.registered(&grant.app, &grant.key).await?;
        Access::new(grant, &allowed)
    }

    /// Reads the registry on every request, so that a removed key stops at once.
    async fn registered(&self, app: &str, key: &str) -> Result<(String, BTreeSet<String>), Denied> {
        let key = app_keys::Entity::find_by_id((app.to_owned(), key.to_owned()))
            .one(self.db)
            .await?
            .ok_or(Denied::Unauthorized)?;
        let app = apps::Entity::find_by_id(app)
            .one(self.db)
            .await?
            .ok_or(Denied::Unauthorized)?;
        let routes = serde_json::from_str(&app.routes).map_err(|_| Denied::Unauthorized)?;
        Ok((key.public_key, routes))
    }

    async fn consume(&self, app: &str, id: &str, expires: u64, now: u64) -> Result<(), Denied> {
        use app_requests::{Column as C, Entity};
        let time = |seconds| i64::try_from(seconds).map_err(|_| Denied::Unauthorized);
        let insert = Query::insert()
            .into_table(Entity)
            .columns([C::App, C::Id, C::Expires])
            .values_panic([app.into(), id.into(), time(expires)?.into()])
            .on_conflict(OnConflict::columns([C::App, C::Id]).do_nothing().to_owned())
            .to_owned();
        let backend = self.db.get_database_backend();
        let inserted = self.db.execute(backend.build(&insert)).await?;
        if inserted.rows_affected() != 1 {
            return Err(Denied::Unauthorized);
        }
        Entity::delete_many()
            .filter(C::Expires.lt(time(now.saturating_sub(KEEP_USED_SECONDS))?))
            .exec(self.db)
            .await?;
        Ok(())
    }
}
