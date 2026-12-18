//! Interactive bot: `!menu` posts buttons, a click answers with an ephemeral message to the clicker.
//!
//! ```text
//! MEZON_CLIENT_ID=<bot id> MEZON_API_KEY=<api key> cargo run -p mezon-sdk --example interactive_bot
//! ```
#![allow(clippy::print_stdout, clippy::print_stderr)]

use mezon_sdk::message::interactive::{ButtonBuilder, ButtonStyle};
use mezon_sdk::message::{ChannelMessageContent, OutgoingMessage};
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

    let handle = client.clone();
    client.on_event(move |event| {
        let client = handle.clone();
        async move {
            match event {
                Event::ChannelMessage(raw) => {
                    let msg = Message::from(raw);
                    let wants_menu =
                        msg.content().ok().and_then(|c| c.text).as_deref() == Some("!menu");
                    if !wants_menu || msg.sender_id() == UserId(id) {
                        return;
                    }
                    let row = ButtonBuilder::new()
                        .add_button("yes", "Yes", ButtonStyle::SUCCESS)
                        .add_button("no", "No", ButtonStyle::DANGER)
                        .into_row();
                    let content = ChannelMessageContent::text("Do you like Rust?").with_row(row);
                    if let Err(e) = msg.reply(&client, OutgoingMessage::new(content)).await {
                        eprintln!("menu failed: {e}");
                    }
                }
                Event::MessageButtonClicked(click) => {
                    println!("button {:?} clicked by {}", click.button_id, click.user_id);
                }
                _ => {}
            }
        }
    });

    client.connect().await?;
    println!("connected; send !menu in a channel the bot has joined");
    tokio::signal::ctrl_c().await.ok();
    client.shutdown().await;
    Ok(())
}
