//! Echo bot: repeats every message it sees in a channel, replying to the original.
//!
//! ```text
//! MEZON_CLIENT_ID=<bot id> MEZON_API_KEY=<api key> cargo run -p mezon-sdk --example echo_bot
//! ```
#![allow(clippy::print_stdout, clippy::print_stderr)]

use mezon_sdk::message::OutgoingMessage;
use mezon_sdk::structures::Message;
use mezon_sdk::{Client, Config, Event, UserId};

#[tokio::main]
async fn main() -> mezon_sdk::Result<()> {
    let id: i64 = std::env::var("MEZON_CLIENT_ID")
        .ok()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| mezon_sdk::Error::InvalidInput("set MEZON_CLIENT_ID".into()))?;
    let key = std::env::var("MEZON_API_KEY")
        .map_err(|_| mezon_sdk::Error::InvalidInput("set MEZON_API_KEY".into()))?;

    let client = Client::new(
        Config::builder()
            .client_id(UserId(id))
            .api_key(key)
            .build()?,
    )?;
    let me = UserId(id);
    let handle = client.clone();
    client.on_event(move |event| {
        let client = handle.clone();
        async move {
            let Event::ChannelMessage(raw) = event else {
                return;
            };
            let msg = Message::from(raw);
            if msg.sender_id() == me {
                return; // never answer ourselves
            }
            let Ok(content) = msg.content() else { return };
            let Some(text) = content.text else { return };
            if let Err(e) = msg
                .reply(&client, OutgoingMessage::text(format!("echo: {text}")))
                .await
            {
                eprintln!("reply failed: {e}");
            }
        }
    });

    client.connect().await?;
    println!("connected; press Ctrl-C to stop");
    tokio::signal::ctrl_c().await.ok();
    client.shutdown().await;
    Ok(())
}
