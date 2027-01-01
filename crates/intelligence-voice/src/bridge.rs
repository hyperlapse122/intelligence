//! KAT callback and media endpoint. The caller provides a preconfigured journal.
use crate::{Gateway, journal::Journal};
use axum::{
    Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub enum Mode {
    Realtime {
        gateway: Arc<Gateway>,
        instructions: String,
    },
    Announcement(Vec<u8>),
}
pub struct Bridge {
    pub journal: Arc<Journal>,
    pub mode: Mode,
    pub webhook_secret: Vec<u8>,
    pub origin: String,
}
impl Bridge {
    pub fn router(self: Arc<Self>) -> Router {
        Router::new()
            .route("/{kind}/{operation}", post(callback))
            .route("/media/{token}", get(media))
            .layer(DefaultBodyLimit::max(16384))
            .with_state(self)
    }
}
fn now() -> Option<i64> {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()
}
async fn callback(
    State(bridge): State<Arc<Bridge>>,
    Path((kind, operation)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if uri.query().is_some()
        || headers
            .get(header::CONTENT_TYPE)
            .and_then(|s| s.to_str().ok())
            .and_then(|s| s.split(';').next())
            != Some("application/x-www-form-urlencoded")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(signature) = headers.get("x-signature").and_then(|s| s.to_str().ok()) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some(now) = now() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    match bridge
        .journal
        .webhook(
            &bridge.webhook_secret,
            &bridge.origin,
            &format!("/{kind}/{operation}"),
            &body,
            signature,
            now,
        )
        .await
    {
        Ok(Some(xml)) => (
            [
                (header::CONTENT_TYPE, "application/xml"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            xml,
        )
            .into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::FORBIDDEN.into_response(),
    }
}
async fn media(
    State(bridge): State<Arc<Bridge>>,
    Path(token): Path<String>,
    uri: Uri,
    upgrade: WebSocketUpgrade,
) -> Response {
    if uri.query().is_some()
        || token.len() != 64
        || !token
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    upgrade
        .max_message_size(16384)
        .on_upgrade(move |ws| async move {
            let _ = accept(bridge, token, ws).await;
        })
        .into_response()
}
async fn receive(ws: &mut WebSocket) -> Result<Value, ()> {
    let Some(Ok(Message::Text(text))) = ws.recv().await else {
        return Err(());
    };
    if text.len() > 16384 {
        return Err(());
    }
    serde_json::from_str(&text).map_err(|_| ())
}
async fn accept(bridge: Arc<Bridge>, token: String, mut ws: WebSocket) -> Result<(), ()> {
    let start = tokio::time::timeout(Duration::from_secs(5), async {
        let mut event = receive(&mut ws).await?;
        if event["event"] == "connected" {
            event = receive(&mut ws).await?
        }
        if event["event"] != "start" {
            return Err(());
        }
        Ok::<_, ()>(event["start"].clone())
    })
    .await
    .map_err(|_| ())??;
    let id = start["callId"].as_str().ok_or(())?.to_owned();
    let account = start["accountId"].as_str().ok_or(())?;
    let tracks = start["tracks"]
        .as_array()
        .ok_or(())?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or(()))
        .collect::<Result<Vec<_>, _>>()?;
    bridge
        .journal
        .claim(
            &id,
            &token,
            account,
            &tracks,
            &start["mediaFormat"],
            now().ok_or(())?,
        )
        .await
        .map_err(|_| ())?;
    match &bridge.mode {
        Mode::Realtime {
            gateway,
            instructions,
        } => {
            let journal = bridge.journal.clone();
            let played_id = id.clone();
            let session = gateway.realtime(ws, instructions, move || {
                let journal = journal.clone();
                let id = played_id.clone();
                tokio::spawn(async move {
                    let _ = journal.played(&id).await;
                });
            });
            let terminal = async {
                loop {
                    if bridge.journal.terminal(&id).await.map_err(|_| ())? {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            };
            tokio::select! { result=tokio::time::timeout(Duration::from_secs(60),session)=>result.map_err(|_|())?.map_err(|_|()), result=terminal=>result }
        }
        Mode::Announcement(audio) => announce(ws, audio, &bridge.journal, &id).await,
    }
}
async fn announce(mut ws: WebSocket, audio: &[u8], journal: &Journal, id: &str) -> Result<(), ()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    if !(160..=240000).contains(&audio.len()) {
        return Err(());
    }
    let mut mark = [0u8; 16];
    getrandom::getrandom(&mut mark).map_err(|_| ())?;
    let mark = mark.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut frames = audio.chunks(160);
    let mut clock = tokio::time::interval(Duration::from_millis(20));
    let mut finished = false;
    loop {
        tokio::select! {
            _=clock.tick(),if !finished=>{if let Some(frame)=frames.next(){let mut data=frame.to_vec();data.resize(160,0xff);let packet=serde_json::json!({"event":"media","media":{"payload":STANDARD.encode(data)}});ws.send(Message::Text(packet.to_string().into())).await.map_err(|_|())?;}else{let packet=serde_json::json!({"event":"mark","mark":{"name":mark}});ws.send(Message::Text(packet.to_string().into())).await.map_err(|_|())?;finished=true;}},
            incoming=receive(&mut ws)=>{let incoming=incoming?;if incoming["event"]=="stop"{return Ok(())}else if finished&&incoming["event"]=="mark"&&incoming["mark"]["name"]==mark{journal.played(id).await.map_err(|_|())?;return Ok(())}},
            _=tokio::time::sleep(Duration::from_secs(5)),if finished=>return Err(())
        }
    }
}
