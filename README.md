# mezon-sdk-rs

Async Rust SDK for building bots and apps on [Mezon](https://mezon.ai) — a ground-up, tested port of
[mezon-sdk-python](https://github.com/phuvinh010701/mezon-sdk-python).

> **Status: 0.1.0, first release.** Milestones M0–M7 are implemented, tested against a mock gateway and
> verified against the live Mezon gateway (`tests/e2e_full.rs`); see [docs/07-roadmap.md](docs/07-roadmap.md) and the
> [parity matrix](docs/parity/matrix.md). Not published to crates.io yet.

## Quick start

```rust,no_run
use mezon_sdk::message::OutgoingMessage;
use mezon_sdk::structures::Message;
use mezon_sdk::{Client, Config, Event, UserId};

# async fn run() -> mezon_sdk::Result<()> {
let client = Client::new(Config::builder().client_id(UserId(1234)).api_key("api-key".to_owned()).build()?)?;
let me = client.clone();
client.on_event(move |event| {
    let client = me.clone();
    async move {
        if let Event::ChannelMessage(raw) = event {
            let msg = Message::from(raw);
            if msg.content().ok().and_then(|c| c.text).as_deref() == Some("!ping") {
                let _ = msg.reply(&client, OutgoingMessage::text("pong")).await;
            }
        }
    }
});
client.connect().await?; // authenticates, connects, keeps the connection alive
# Ok(()) }
```

More: `crates/mezon-sdk/examples/{echo_bot,interactive_bot}.rs`. Optional features: `token` (MMN token transfers).

## Known limitations

Observed against the live gateway with a bot account; the SDK exposes the calls, the server refuses them:

- `403 Permission denied`: `list_emojis`, `list_stickers`, `list_channels_by_user`, the three
  `notification_*_setting` queries and `list_quick_menu_access`.
- `leave_channel` is answered `400 unhandled message`.
- `create_channel` for a clan channel or thread is answered with error code 3 (DM creation works).

## Why a new implementation rather than a translation

Typed IDs and events, bounded back-pressure, one reconnect state machine, no secret leakage, deterministic shutdown,
and a protocol layer generated straight from the upstream `.proto` files. Details: [docs/01-python-sdk-analysis.md](docs/01-python-sdk-analysis.md).

## Documentation

[docs/README.md](docs/README.md) is the index. Contributors and coding agents: read [AGENTS.md](AGENTS.md) first.

## Development

```bash
export PATH=/opt/homebrew/opt/rustup/bin:$PATH   # macOS/Homebrew; rustup honours rust-toolchain.toml
brew install just cargo-nextest cargo-deny typos-cli
just ci
```

Licensed under Apache-2.0.
