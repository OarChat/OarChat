use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let token = std::env::args()
        .nth(1)
        .expect("usage: ws_smoke <token> <channel_id>");
    let channel_id = std::env::args()
        .nth(2)
        .expect("usage: ws_smoke <token> <channel_id>");
    let mut req = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        "ws://127.0.0.1:8091/v1/ws",
    )?;
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse()?);
    eprintln!("connecting...");
    let (mut socket, _) = timeout(Duration::from_secs(5), connect_async(req)).await??;
    eprintln!("connected");

    let hello = timeout(Duration::from_secs(5), socket.next())
        .await
        .map_err(|_| anyhow::anyhow!("timeout waiting for hello"))?
        .ok_or_else(|| anyhow::anyhow!("socket closed before hello"))??;
    eprintln!("hello: {hello}");

    let client_msg_id = Uuid::new_v4();
    let payload = json!({
        "type": "message.send",
        "client_msg_id": client_msg_id,
        "channel_id": channel_id,
        "body": { "text": "WebSocket smoke test" }
    });
    socket
        .send(Message::Text(payload.to_string().into()))
        .await?;
    eprintln!("sent message.send; waiting for ack/created");

    let mut saw_ack = false;
    let mut saw_created = false;
    for _ in 0..8 {
        let next = timeout(Duration::from_secs(5), socket.next())
            .await
            .map_err(|_| anyhow::anyhow!("timeout waiting for event"))?;
        let Some(message) = next else { break };
        let message = message?;
        eprintln!("recv: {message}");
        let text = message.to_text()?;
        saw_ack |= text.contains("message.ack");
        saw_created |= text.contains("message.created");
        if saw_ack && saw_created {
            eprintln!("ws smoke ok (ack + fanout)");
            return Ok(());
        }
    }
    anyhow::bail!("missing ack={saw_ack} created={saw_created}")
}
