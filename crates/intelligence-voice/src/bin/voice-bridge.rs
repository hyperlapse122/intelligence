//! Run one private KAT bridge with a persistent operator journal.
use intelligence_voice::{
    Gateway,
    bridge::{Bridge, Mode},
    journal::Journal,
};
use serde::Deserialize;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::{env, path::Path, sync::Arc};
#[derive(Deserialize)]
struct Settings {
    call_store: String,
    account_id: String,
    from: String,
    webhook_secret: String,
    handle_secret: String,
    callback_origin: String,
}
fn required(name: &str) -> Result<String, String> {
    env::var(name)
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing {name}"))
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = required("INTELLIGENCE_VOICE_CONFIG")?;
    let settings: Settings = serde_json::from_slice(&std::fs::read(config)?)?;
    let origin = url::Url::parse(&settings.callback_origin)?;
    if !Path::new(&settings.call_store).is_absolute()
        || settings.handle_secret.len() < 32
        || settings.webhook_secret.is_empty()
        || origin.scheme() != "https"
        || origin.host_str().is_none()
        || !origin.username().is_empty()
        || origin.path() != "/"
        || origin.query().is_some()
        || origin.fragment().is_some()
        || settings.callback_origin.ends_with('/')
    {
        return Err("Invalid voice settings".into());
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&settings.call_store)
                .create_if_missing(true),
        )
        .await?;
    let journal = Arc::new(
        Journal::open(pool, &settings.account_id, &settings.from)
            .await
            .map_err(|_| "Cannot open voice journal")?,
    );
    let gateway = Gateway::new(
        &required("CLOUDFLARE_ACCOUNT_ID")?,
        &required("AI_GATEWAY_TOKEN")?,
    )
    .map_err(|_| "Invalid AI Gateway settings")?;
    let mode = match env::var("INTELLIGENCE_VOICE_ANNOUNCEMENT") {
        Ok(text) => {
            let request = gateway
                .announcement(&text)
                .map_err(|_| "Invalid announcement")?;
            Mode::Announcement(
                gateway
                    .send(request)
                    .await
                    .map_err(|_| "Announcement unavailable")?,
            )
        }
        Err(_) => {
            let instructions = required("INTELLIGENCE_VOICE_INSTRUCTIONS")?;
            if instructions.chars().count() > 4096 {
                return Err("Instructions too long".into());
            }
            Mode::Realtime {
                gateway: Arc::new(gateway),
                instructions,
            }
        }
    };
    let bridge = Arc::new(Bridge {
        journal,
        mode,
        webhook_secret: settings.webhook_secret.into_bytes(),
        origin: settings.callback_origin,
    });
    let bind = env::var("INTELLIGENCE_VOICE_BIND").unwrap_or_else(|_| "127.0.0.1:8081".into());
    let listener = tokio::net::TcpListener::bind(bind).await?;
    axum::serve(listener, bridge.router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
