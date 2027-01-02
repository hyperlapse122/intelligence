//! One provider connection per claimed KAT media stream.
use crate::{
    Gateway,
    dialogue::{self, Dialogue},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::{
    WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

#[derive(Debug)]
pub enum Error {
    Configuration,
    Connection,
    Protocol,
    Frame,
}
async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    value: Value,
) -> Result<(), Error> {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .map_err(|_| Error::Connection)
}
async fn event<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
) -> Result<Value, Error> {
    let msg = ws
        .next()
        .await
        .ok_or(Error::Connection)?
        .map_err(|_| Error::Connection)?;
    let Message::Text(text) = msg else {
        return Err(Error::Protocol);
    };
    if text.len() > 524288 {
        return Err(Error::Frame);
    }
    serde_json::from_str(&text).map_err(|_| Error::Protocol)
}
async fn media_send(ws: &mut axum::extract::ws::WebSocket, value: Value) -> Result<(), Error> {
    ws.send(axum::extract::ws::Message::Text(value.to_string().into()))
        .await
        .map_err(|_| Error::Connection)
}
async fn media_event(ws: &mut axum::extract::ws::WebSocket) -> Result<Value, Error> {
    let message = ws
        .recv()
        .await
        .ok_or(Error::Connection)?
        .map_err(|_| Error::Connection)?;
    let axum::extract::ws::Message::Text(text) = message else {
        return Err(Error::Protocol);
    };
    if text.len() > 524288 {
        return Err(Error::Frame);
    }
    serde_json::from_str(&text).map_err(|_| Error::Protocol)
}
impl Gateway {
    /// Opens only the configured BYOK gateway. No redirect or direct-provider fallback.
    pub async fn realtime<F>(
        &self,
        media: axum::extract::ws::WebSocket,
        instructions: &str,
        played: F,
    ) -> Result<(), Error>
    where
        F: FnMut(),
    {
        if instructions.trim().is_empty() || instructions.chars().count() > 4096 {
            return Err(Error::Configuration);
        }
        let url = format!(
            "wss://gateway.ai.cloudflare.com/v1/{}/intelligence/openai?model=gpt-realtime-mini",
            self.account
        );
        let mut request = url
            .into_client_request()
            .map_err(|_| Error::Configuration)?;
        request.headers_mut().insert(
            "cf-aig-authorization",
            format!("Bearer {}", self.token)
                .parse()
                .map_err(|_| Error::Configuration)?,
        );
        request
            .headers_mut()
            .insert("cf-aig-byok-alias", "default".parse().unwrap());
        request
            .headers_mut()
            .insert("cf-aig-collect-log", "false".parse().unwrap());
        request
            .headers_mut()
            .insert("sec-websocket-protocol", "realtime".parse().unwrap());
        let (model, _) = tokio::time::timeout(Duration::from_secs(8), connect_async(request))
            .await
            .map_err(|_| Error::Connection)?
            .map_err(|_| Error::Connection)?;
        run_connected(media, model, instructions, played).await
    }
}
async fn run_connected<S, F>(
    mut media: axum::extract::ws::WebSocket,
    mut model: WebSocketStream<S>,
    instructions: &str,
    mut played: F,
) -> Result<(), Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnMut(),
{
    if tokio::time::timeout(Duration::from_secs(10), event(&mut model))
        .await
        .map_err(|_| Error::Connection)??["type"]
        != "session.created"
    {
        return Err(Error::Protocol);
    }
    send(
        &mut model,
        json!({"type":"session.update","session":dialogue::session(instructions)}),
    )
    .await?;
    let response = tokio::time::timeout(Duration::from_secs(10), event(&mut model))
        .await
        .map_err(|_| Error::Connection)??;
    if response["type"] != "session.updated"
        || response["session"]["tools"] != json!([])
        || !response["session"]["audio"]["input"]["transcription"].is_null()
        || response["session"]["audio"]["input"]["format"]["type"] != "audio/pcmu"
        || response["session"]["audio"]["output"]["format"]["type"] != "audio/pcmu"
    {
        return Err(Error::Protocol);
    }
    send(&mut model, json!({"type":"response.create"})).await?;
    let mut state = Dialogue::default();
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    loop {
        tokio::select! {
            packet=media_event(&mut media)=>{
                let packet=packet?;
                match packet["event"].as_str(){
                    Some("stop")=>return Ok(()),
                    Some("mark")=>{if state.acknowledged(packet["mark"]["name"].as_str().ok_or(Error::Protocol)?){played();}},
                    Some("media")=>{
                        if packet["media"]["track"]!="inbound"{return Err(Error::Frame)}
                        let chunk=packet["media"]["chunk"].as_u64().or_else(||packet["media"]["chunk"].as_str().and_then(|s|s.parse().ok())).ok_or(Error::Frame)?;
                        let action=state.inbound(chunk,packet["media"]["payload"].as_str().ok_or(Error::Frame)?).map_err(|_|Error::Frame)?;send(&mut model,action).await?;
                    },_=>return Err(Error::Protocol)
                }
            },
            packet=event(&mut model)=>{
                let packet=packet?;let kind=packet["type"].as_str().ok_or(Error::Protocol)?;
                match kind{
                    "error"=>return Err(Error::Protocol),
                    "input_audio_buffer.speech_started"=>for action in state.speech_started(){if action.get("event").is_some(){media_send(&mut media,action).await?}else{send(&mut model,action).await?}},
                    "input_audio_buffer.speech_stopped"=>state.speech_stopped(),
                    "response.created"=>state.response(packet["response"]["id"].as_str().ok_or(Error::Protocol)?),
                    "response.done" if packet["response"]["status"]=="failed"=>return Err(Error::Protocol),
                    "response.output_audio.delta"=>state.audio(packet["response_id"].as_str().ok_or(Error::Protocol)?,packet["item_id"].as_str().ok_or(Error::Protocol)?,packet["delta"].as_str().ok_or(Error::Protocol)?).map_err(|_|Error::Frame)?,
                    "response.output_audio.done"=>state.audio_done(packet["response_id"].as_str().ok_or(Error::Protocol)?).map_err(|_|Error::Frame)?,_=>{}
                }
            },
            _=tick.tick()=>{
                let mark=format!("{:x}", rand_mark()?);
                if let Some(packet)=state.next_packet(&mark){media_send(&mut media,packet).await?}
            }
        }
    }
}
fn rand_mark() -> Result<u128, Error> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|_| Error::Configuration)?;
    Ok(u128::from_be_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        extract::{State, WebSocketUpgrade},
        response::IntoResponse,
        routing::get,
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    async fn incoming(
        State((model, played)): State<(String, Arc<AtomicBool>)>,
        upgrade: WebSocketUpgrade,
    ) -> impl IntoResponse {
        upgrade.on_upgrade(move |media| async move {
            let (socket, _) = connect_async(model).await.unwrap();
            run_connected(media, socket, "fixture", move || {
                played.store(true, Ordering::SeqCst)
            })
            .await
            .unwrap();
        })
    }
    #[tokio::test]
    async fn mocked_bidirectional_audio_and_playback_ack() {
        let model_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let model_addr = model_listener.local_addr().unwrap();
        let model_task = tokio::spawn(async move {
            let (stream, _) = model_listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            send(&mut ws, json!({"type":"session.created"}))
                .await
                .unwrap();
            let config = event(&mut ws).await.unwrap();
            send(
                &mut ws,
                json!({"type":"session.updated","session":config["session"]}),
            )
            .await
            .unwrap();
            assert_eq!(event(&mut ws).await.unwrap()["type"], "response.create");
            let inbound = event(&mut ws).await.unwrap();
            assert_eq!(inbound["type"], "input_audio_buffer.append");
            send(
                &mut ws,
                json!({"type":"response.created","response":{"id":"r"}}),
            )
            .await
            .unwrap();
            send(&mut ws,json!({"type":"response.output_audio.delta","response_id":"r","item_id":"i","delta":STANDARD.encode(vec![1;160])})).await.unwrap();
            send(
                &mut ws,
                json!({"type":"response.output_audio.done","response_id":"r"}),
            )
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        let played = Arc::new(AtomicBool::new(false));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new()
            .route("/", get(incoming))
            .with_state((format!("ws://{model_addr}"), played.clone()));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (mut media, _) = connect_async(format!("ws://{addr}")).await.unwrap();
        send(&mut media,json!({"event":"media","media":{"track":"inbound","chunk":1,"payload":STANDARD.encode(vec![0;160])}})).await.unwrap();
        assert_eq!(event(&mut media).await.unwrap()["event"], "media");
        let mark = event(&mut media).await.unwrap();
        assert_eq!(mark["event"], "mark");
        send(&mut media, mark).await.unwrap();
        send(&mut media, json!({"event":"stop"})).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !played.load(Ordering::SeqCst) {
                tokio::task::yield_now().await
            }
        })
        .await
        .unwrap();
        model_task.await.unwrap();
        server.abort();
    }
}
