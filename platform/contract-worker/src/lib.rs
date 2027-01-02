//! Runs contract cases inside workerd, next to D1. For tests only.
#![cfg(target_arch = "wasm32")]
use platform_contract::{Fail, World, find, guards_without, schema};
use platform_store::sql::Dialect;
use platform_store_d1::D1Store;
use platform_vault::{Entropy, VaultError};
use std::time::Duration;
use worker::send::SendFuture;
use worker::{Context, Date, Delay, Env, Request, Response, Result, event};

struct Random;
impl Entropy for Random {
    fn fill(&self, out: &mut [u8]) -> std::result::Result<(), VaultError> {
        getrandom::fill(out).map_err(|_| VaultError::Random)
    }
}

async fn apply(env: &Env, statements: Vec<String>) -> Result<Response> {
    let db = env.d1("DB")?;
    db.batch(statements.into_iter().map(|sql| db.prepare(sql)).collect())
        .await?;
    Response::ok("ok")
}

#[event(fetch)]
async fn fetch(request: Request, env: Env, _: Context) -> Result<Response> {
    let key = env.secret("CONTRACT_KEY")?.to_string();
    if key.len() < 32 || request.headers().get("x-contract-key")?.as_ref() != Some(&key) {
        return Response::error("not found", 404);
    }
    let path = request.path();
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    match parts[..] {
        ["schema"] => apply(&env, schema(Dialect::Sqlite)).await,
        ["guards", "all"] => apply(&env, guards_without(Dialect::Sqlite, None)).await,
        ["guards", guard] => apply(&env, guards_without(Dialect::Sqlite, Some(guard))).await,
        ["run", name, run] => {
            let Some(case) = find(name) else {
                return Response::error("no such case", 404);
            };
            let store = D1Store::new(env.d1("DB")?);
            let world = World {
                store: &store,
                entropy: &Random,
                pause: &|ms| {
                    let wait = Delay::from(Duration::from_millis(ms.into()));
                    Box::pin(SendFuture::new(wait))
                },
                now_ms: &|| i64::try_from(Date::now().as_millis()).unwrap_or(i64::MAX),
                run: run.into(),
            };
            Response::ok(match (case.run)(&world).await {
                Ok(note) => format!("ok {note}"),
                Err(Fail::Violation(why)) => format!("violation {why}"),
                Err(Fail::Broken(why)) => format!("broken {why}"),
            })
        }
        _ => Response::error("not found", 404),
    }
}
