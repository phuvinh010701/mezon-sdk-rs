//! Live end-to-end tests against a real Mezon gateway.
//!
//! They do nothing (and pass) unless `MEZON_E2E=1` is set together with `MEZON_CLIENT_ID` and
//! `MEZON_API_KEY` in the process environment. Optional: `MEZON_E2E_CLAN_ID`, `MEZON_E2E_CHANNEL_ID`
//! (a text channel the bot may write to; otherwise the first text channel of the clan is used) and
//! `MEZON_E2E_USER_ID` (a user for ephemeral messages and a DM). The tests send, edit, react to and
//! delete their own messages; they never transfer tokens.
//!
//! ```text
//! set -a; source .env; set +a
//! MEZON_E2E=1 cargo nextest run -p mezon-sdk --all-features --test e2e --no-capture
//! ```
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    dead_code
)]

use std::future::Future;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mezon_protocol::api::ChannelDescription;
use mezon_sdk::message::{ChannelType, MessageTarget, OutgoingMessage};
use mezon_sdk::rpc::ChannelQuery;
use mezon_sdk::structures::Channel;
use mezon_sdk::{
    ChannelId, ClanId, Client, Config, ConnectionState, Error, MessageId, Result, UserId,
};

/// Upper bound for every live step.
const STEP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
struct Env {
    client_id: i64,
    api_key: String,
    clan: Option<i64>,
    channel: Option<i64>,
    user: Option<i64>,
}

fn var_i64(name: &str) -> Option<i64> {
    let v = std::env::var(name).ok()?;
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    Some(
        v.parse()
            .unwrap_or_else(|_| panic!("{name} must be a decimal id")),
    )
}

/// The live configuration, or `None` (test skipped) when E2E is not enabled.
fn env(test: &str) -> Option<Env> {
    if std::env::var("MEZON_E2E").ok().as_deref() != Some("1") {
        eprintln!("[e2e] {test}: skipped (set MEZON_E2E=1 to run)");
        return None;
    }
    let (Some(client_id), Ok(api_key)) =
        (var_i64("MEZON_CLIENT_ID"), std::env::var("MEZON_API_KEY"))
    else {
        eprintln!("[e2e] {test}: skipped (MEZON_CLIENT_ID / MEZON_API_KEY not set)");
        return None;
    };
    if api_key.trim().is_empty() {
        eprintln!("[e2e] {test}: skipped (MEZON_API_KEY is empty)");
        return None;
    }
    Some(Env {
        client_id,
        api_key: api_key.trim().to_owned(),
        clan: var_i64("MEZON_E2E_CLAN_ID"),
        channel: var_i64("MEZON_E2E_CHANNEL_ID"),
        user: var_i64("MEZON_E2E_USER_ID"),
    })
}

fn client(env: &Env) -> Client {
    let cfg = Config::builder()
        .client_id(UserId(env.client_id))
        .api_key(env.api_key.clone())
        .build()
        .expect("valid config");
    Client::new(cfg).expect("client")
}

async fn step<T>(what: &str, fut: impl Future<Output = Result<T>>) -> T {
    match tokio::time::timeout(STEP, fut).await {
        Ok(Ok(v)) => {
            eprintln!("[e2e] ok: {what}");
            v
        }
        Ok(Err(e)) => panic!("[e2e] {what} failed: {e} ({:?})", e.kind()),
        Err(_) => panic!("[e2e] {what} timed out after {STEP:?}"),
    }
}

fn marker() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("mezon-sdk-rs e2e {ms}")
}

/// The clan and text channel to write to: from the environment, else discovered.
async fn pick_channel(c: &Client, env: &Env) -> (ClanId, ChannelDescription) {
    if let Some(ch) = env.channel {
        let desc = step("channel_detail", c.channel_detail(ChannelId(ch))).await;
        return (ClanId(desc.clan_id), desc);
    }
    let clan = match env.clan {
        Some(id) => ClanId(id),
        None => {
            let clans = step("list_clans", c.list_clans()).await;
            let first = clans
                .iter()
                .find(|cl| cl.clan_id != 0)
                .expect("the bot belongs to no clan; set MEZON_E2E_CLAN_ID");
            ClanId(first.clan_id)
        }
    };
    let channels = step(
        "list_channels(text)",
        c.list_channels(ChannelQuery::clan(clan).channel_type(ChannelType::Channel)),
    )
    .await;
    let desc = channels
        .into_iter()
        .find(|d| d.channel_private == 0)
        .expect("no public text channel found; set MEZON_E2E_CHANNEL_ID");
    (clan, desc)
}

#[tokio::test]
async fn e2e_authenticate_and_renew() {
    let Some(env) = env("authenticate_and_renew") else {
        return;
    };
    let c = client(&env);
    let s1 = step("authenticate", c.authenticate()).await;
    assert_ne!(s1.user_id.get(), 0, "session carries the bot user id");
    assert!(
        !s1.ws_url.is_empty() || s1.tcp_url.is_some(),
        "session names a realtime endpoint"
    );
    assert!(
        !format!("{s1:?}").contains(&env.api_key),
        "Debug hides secrets"
    );
    let s2 = step("ensure_valid_session(force)", c.ensure_valid_session(true)).await;
    assert_eq!(s1.user_id, s2.user_id);
    let s3 = step("ensure_valid_session", c.ensure_valid_session(false)).await;
    assert!(
        std::sync::Arc::ptr_eq(&s2, &s3),
        "a fresh session is reused"
    );
}

#[tokio::test]
async fn e2e_bad_credentials_are_an_auth_error() {
    let Some(mut env) = env("bad_credentials") else {
        return;
    };
    env.api_key = String::from("definitely-not-a-valid-key");
    let err = tokio::time::timeout(STEP, client(&env).authenticate())
        .await
        .expect("answers in time")
        .unwrap_err();
    assert!(
        matches!(err, Error::Auth(_) | Error::Http { .. }),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn e2e_message_lifecycle() {
    let Some(env) = env("message_lifecycle") else {
        return;
    };
    let c = client(&env);
    step("connect", c.connect()).await;
    let clans = step("list_clans", c.list_clans()).await;
    eprintln!("[e2e] bot is in {} clan(s)", clans.len());

    let (clan, desc) = pick_channel(&c, &env).await;
    let channel = Channel::from_desc(desc);
    let target: MessageTarget = channel.target().expect("text channel target");
    step("join_clan", c.join_clan(clan)).await;
    step("channel.join", channel.join(&c)).await;
    step("send_typing", c.send_typing(&target, None)).await;

    let text = marker();
    let ack = step(
        "send_message",
        c.send_message(&target, &OutgoingMessage::text(text.clone())),
    )
    .await;
    assert_ne!(ack.message_id, 0, "the server assigned a message id");
    let id = MessageId(ack.message_id);

    // From here on, always try to delete the message, even if a step fails.
    let outcome = tokio::spawn({
        let (c, target, env, text) = (c.clone(), target, env.clone(), text.clone());
        async move {
            step(
                "update_message",
                c.update_message(
                    &target,
                    id,
                    &OutgoingMessage::text(format!("{text} (edited)")),
                    ack.create_time_seconds,
                ),
            )
            .await;
            // The gateway may refuse bots the emoji list (403 observed live); react anyway.
            let listed = match c.list_emojis(Some(clan)).await {
                Ok(list) => list.into_iter().next().map(|e| (e.id, e.shortname)),
                Err(e) => {
                    eprintln!("[e2e] list_emojis not allowed for this bot: {e}");
                    None
                }
            };
            let real = std::env::var("MEZON_E2E_EMOJI_ID")
                .ok()
                .and_then(|v| v.parse().ok())
                .map(|id| (id, ":e2e:".to_owned()))
                .or(listed);
            let me = UserId(env.client_id);
            if let Some((emoji_id, name)) = real {
                step("react", c.react(&target, id, emoji_id, &name, me, false)).await;
                step(
                    "react(remove)",
                    c.react(&target, id, emoji_id, &name, me, true),
                )
                .await;
            } else {
                // Best effort without a real emoji id: report what the server says, do not fail.
                match c.react(&target, id, 0, "👍", me, false).await {
                    Ok(()) => eprintln!("[e2e] ok: react (unicode, no emoji id)"),
                    Err(e) => eprintln!("[e2e] react without an emoji id was refused: {e}"),
                }
            }
            if let Some(user) = env.user {
                let eph = step(
                    "send_ephemeral",
                    c.send_ephemeral(
                        &target,
                        &OutgoingMessage::text(format!("{text} (ephemeral)")),
                        &[UserId(user)],
                    ),
                )
                .await;
                if eph.message_id != 0 {
                    step(
                        "delete_ephemeral",
                        c.delete_ephemeral(&target, MessageId(eph.message_id), &[UserId(user)]),
                    )
                    .await;
                }
            } else {
                eprintln!("[e2e] MEZON_E2E_USER_ID not set; ephemeral step skipped");
            }
        }
    })
    .await;
    step("delete_message", c.delete_message(&target, id, None, false)).await;
    c.shutdown().await;
    if let Err(e) = outcome {
        std::panic::resume_unwind(e.into_panic());
    }
}

#[tokio::test]
async fn e2e_direct_message() {
    let Some(env) = env("direct_message") else {
        return;
    };
    let Some(user) = env.user else {
        eprintln!("[e2e] direct_message: skipped (MEZON_E2E_USER_ID not set)");
        return;
    };
    let c = client(&env);
    step("connect", c.connect()).await;
    let dm = step("create_dm_channel", c.create_dm_channel(UserId(user))).await;
    let target = MessageTarget::dm(ChannelId(dm.channel_id));
    let ack = step(
        "send DM",
        c.send_message(&target, &OutgoingMessage::text(marker())),
    )
    .await;
    step(
        "delete DM",
        c.delete_message(&target, MessageId(ack.message_id), None, false),
    )
    .await;
    c.shutdown().await;
}

#[tokio::test]
async fn e2e_reconnect_and_shutdown() {
    let Some(env) = env("reconnect_and_shutdown") else {
        return;
    };
    // First connection, then a clean shutdown: the state machine must end in Closed.
    let a = client(&env);
    let state = a.connection_state();
    step("connect #1", a.connect()).await;
    assert_eq!(*state.borrow(), ConnectionState::Connected);
    step("list_clans #1", a.list_clans()).await;
    tokio::time::timeout(STEP, a.shutdown())
        .await
        .expect("shutdown in time");
    assert_eq!(*state.borrow(), ConnectionState::Closed);
    assert!(matches!(
        a.list_clans().await,
        Err(Error::Disconnected | Error::Closed)
    ));

    // A dropped session must be recoverable: a new client logs in and works again. (Automatic
    // reconnects after a transport drop are covered against the mock gateway in tests/socket.rs and
    // tests/rpc_extra.rs; a live server cannot be made to drop us on demand.)
    let b = client(&env);
    step("connect #2", b.connect()).await;
    let session = b.session().expect("authenticated");
    step(
        "forced renewal while connected",
        b.ensure_valid_session(true),
    )
    .await;
    assert!(!std::sync::Arc::ptr_eq(&session, &b.session().unwrap()));
    step("list_clans after renewal", b.list_clans()).await;
    // Stay connected across a couple of heartbeats (15 s) to prove the link is stable.
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(*b.connection_state().borrow(), ConnectionState::Connected);
    step("list_clans after heartbeats", b.list_clans()).await;
    b.shutdown().await;
}

#[cfg(feature = "token")]
#[tokio::test]
async fn e2e_token_read_only() {
    let Some(env) = env("token_read_only") else {
        return;
    };
    let c = client(&env);
    step("authenticate", c.authenticate()).await;
    let me = UserId(env.client_id);
    let addr = Client::mmn_address(me).unwrap();
    eprintln!("[e2e] bot ledger address {addr}");
    let latest = step(
        "current_nonce(latest)",
        c.current_nonce(me, mezon_sdk::NonceTag::Latest),
    )
    .await;
    let pending = step(
        "current_nonce(pending)",
        c.current_nonce(me, mezon_sdk::NonceTag::Pending),
    )
    .await;
    assert!(pending >= latest);
}
