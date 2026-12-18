//! Exhaustive live test: every public operation of the SDK against a real gateway.
//!
//! One test, many independent checks: a failing check is recorded and the run goes on. The report is
//! printed and written to `target/tmp/e2e-report.txt` after every line.
//!
//! Required: `MEZON_E2E=1`, `MEZON_CLIENT_ID`, `MEZON_API_KEY`, `MEZON_E2E_CLAN_ID`,
//! `MEZON_E2E_CHANNEL_ID`. Optional: `MEZON_E2E_USER_ID`, `MEZON_E2E_EMOJI_ID`.
//! Opt-in, because they leave traces or affect others: `MEZON_E2E_CREATE_CHANNEL=1`,
//! `MEZON_E2E_ROLE_ID=<id>`, `MEZON_E2E_VOICE=1`, `MEZON_E2E_MEDIA_URL=<url>` (with VOICE),
//! `MEZON_E2E_SEND_TOKEN=<amount>` (two real transfers of that many tokens to the user),
//! `MEZON_E2E_INTERACTIVE=1` (waits for a person to click, pick and type in the channel).
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mezon_protocol::api::{
    CreateChannelDescRequest, CreatePollRequest, QuickMenuAccess, UpdateRoleRequest,
};
use mezon_protocol::rtapi::{
    ChannelMessageAck, Envelope, VoiceJoinedEvent, VoiceLeavedEvent, envelope,
};
use mezon_sdk::agent::{MeetTokenRequest, PlayMediaRequest, SseState};
use mezon_sdk::cache::{Cache, CacheConfig};
use mezon_sdk::message::interactive::{
    ActionRow, ButtonBuilder, ButtonStyle, InteractiveBuilder, MessageComponent, SelectOption,
    SelectProps,
};
use mezon_sdk::message::{
    AttachmentBuilder, ChannelMessageContent, ChannelType, MarkdownType, MessageCode,
    OutgoingMessage, RichText,
};
use mezon_sdk::rpc::ChannelQuery;
use mezon_sdk::store::MemoryMessageStore;
use mezon_sdk::structures::{Channel, Clan, Message, User};
use mezon_sdk::{
    ChannelId, ClanId, Client, Config, ConnectionState, Error, Event, MessageId, Result,
    SocketConfig, TransportKind, UserId,
};

const STEP: Duration = Duration::from_secs(30);
const EVENT_WAIT: Duration = Duration::from_secs(8);

fn var(name: &str) -> Option<String> {
    let v = std::env::var(name).ok()?.trim().to_owned();
    (!v.is_empty()).then_some(v)
}

/// An opt-in switch: `1` or `true`. Anything else that is set is reported, so that a typo is visible.
fn enabled(name: &str) -> bool {
    match var(name) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("true") => true,
        Some(v) => {
            eprintln!("[e2e] {name}={v:?} is not 1 or true: ignored");
            false
        }
        None => false,
    }
}

fn id(name: &str) -> Option<i64> {
    var(name).map(|v| {
        v.parse()
            .unwrap_or_else(|_| panic!("{name} must be a decimal id"))
    })
}

#[derive(Default)]
struct Report {
    lines: Vec<String>,
    failed: usize,
}

impl Report {
    fn line(&mut self, status: &str, what: &str, detail: &str) {
        let l = format!(
            "{status:4} {what}{}{detail}",
            if detail.is_empty() { "" } else { " — " }
        );
        eprintln!("[e2e] {l}");
        self.lines.push(l);
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("e2e-report.txt");
        let _ = std::fs::write(path, self.lines.join("\n") + "\n");
    }

    fn skip(&mut self, what: &str, why: &str) {
        self.line("SKIP", what, why);
    }

    fn assert(&mut self, what: &str, ok: bool, detail: &str) {
        if !ok {
            self.failed += 1;
        }
        self.line(
            if ok { "PASS" } else { "FAIL" },
            what,
            if ok { "" } else { detail },
        );
    }

    /// Operations the gateway is known to refuse to bots: a refusal is reported, not failed.
    async fn refused<T>(&mut self, what: &str, fut: impl Future<Output = Result<T>>) {
        match tokio::time::timeout(STEP, fut).await {
            Ok(Ok(_)) => self.line("PASS", what, ""),
            Ok(Err(Error::Server { code, message }))
                if code == 403 || message == "unhandled message" =>
            {
                self.line("DENY", what, &message);
            }
            Ok(Err(e)) => {
                self.failed += 1;
                self.line("FAIL", what, &format!("{e} ({:?})", e.kind()));
            }
            Err(_) => {
                self.failed += 1;
                self.line("FAIL", what, "timed out");
            }
        }
    }

    async fn check<T>(&mut self, what: &str, fut: impl Future<Output = Result<T>>) -> Option<T> {
        match tokio::time::timeout(STEP, fut).await {
            Ok(Ok(v)) => {
                self.line("PASS", what, "");
                Some(v)
            }
            Ok(Err(e)) => {
                self.failed += 1;
                self.line("FAIL", what, &format!("{e} ({:?})", e.kind()));
                None
            }
            Err(_) => {
                self.failed += 1;
                self.line("FAIL", what, "timed out");
                None
            }
        }
    }
}

#[derive(Clone)]
struct Seen(Arc<Mutex<Vec<Event>>>);

impl Seen {
    fn record(client: &Client) -> Self {
        let seen = Self(Arc::default());
        let (mut events, sink) = (client.events(), seen.clone());
        tokio::spawn(async move {
            while let Some(e) = events.next().await {
                sink.0.lock().unwrap().push(e);
            }
        });
        seen
    }

    async fn find<T>(&self, pick: impl Fn(&Event) -> Option<T>) -> Option<T> {
        self.find_within(EVENT_WAIT, pick).await
    }

    async fn find_within<T>(
        &self,
        wait: Duration,
        pick: impl Fn(&Event) -> Option<T>,
    ) -> Option<T> {
        let until = Instant::now() + wait;
        loop {
            if let Some(v) = self.0.lock().unwrap().iter().find_map(&pick) {
                return Some(v);
            }
            if Instant::now() >= until {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn message(&self, id: MessageId, code: MessageCode) -> Option<Message> {
        self.find(|e| match e {
            Event::ChannelMessage(m) if m.message_id == id.get() && m.code == code.0 => {
                Some(Message::new((**m).clone()))
            }
            _ => None,
        })
        .await
    }

    /// Server push that the gateway may or may not echo to the sender: reported, never failing.
    async fn observe(&self, r: &mut Report, what: &str, pick: impl Fn(&Event) -> bool) {
        match self.find(|e| pick(e).then_some(())).await {
            Some(()) => r.line("PASS", what, ""),
            None => r.line("MISS", what, "no such event received"),
        }
    }
}

struct Env {
    client_id: i64,
    api_key: String,
    clan: ClanId,
    channel: ChannelId,
    user: Option<UserId>,
    emoji: Option<i64>,
}

fn config(env: &Env, transport: TransportKind) -> Config {
    let mut socket = SocketConfig::default();
    socket.transport = transport;
    Config::builder()
        .client_id(UserId(env.client_id))
        .api_key(env.api_key.clone())
        .socket(socket)
        .build()
        .expect("valid config")
}

/// One async fn with this many steps is a very large future in debug builds (the SDK's own futures are
/// a few KiB), so it gets its own thread with a big stack.
#[test]
fn e2e_full() {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(Box::pin(run()));
        })
        .expect("thread")
        .join()
        .expect("e2e_full failed");
}

async fn run() {
    if var("MEZON_E2E").as_deref() != Some("1") {
        eprintln!("[e2e] skipped (set MEZON_E2E=1 to run)");
        return;
    }
    let env = Env {
        client_id: id("MEZON_CLIENT_ID").expect("MEZON_CLIENT_ID"),
        api_key: var("MEZON_API_KEY").expect("MEZON_API_KEY"),
        clan: ClanId(id("MEZON_E2E_CLAN_ID").expect("MEZON_E2E_CLAN_ID")),
        channel: ChannelId(id("MEZON_E2E_CHANNEL_ID").expect("MEZON_E2E_CHANNEL_ID")),
        user: id("MEZON_E2E_USER_ID").map(UserId),
        emoji: id("MEZON_E2E_EMOJI_ID"),
    };
    let tag = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut r = Report::default();
    let client = Client::new(config(&env, TransportKind::Auto)).expect("client");
    let seen = Seen::record(&client);
    let callbacks = Arc::new(Mutex::new(0_usize));
    let counter = Arc::clone(&callbacks);
    client.on_event(move |_| {
        let counter = Arc::clone(&counter);
        async move { *counter.lock().unwrap() += 1 }
    });

    r.check("auth: authenticate", client.authenticate()).await;
    r.check(
        "auth: ensure_valid_session(force)",
        client.ensure_valid_session(true),
    )
    .await;
    if r.check("socket: connect", client.connect()).await.is_none() {
        panic!("cannot go on without a connection");
    }
    let connected = *client.connection_state().borrow() == ConnectionState::Connected;
    r.assert(
        "socket: connection_state is Connected",
        connected,
        "other state",
    );

    let cache = Cache::new(client.clone());
    r.check("cache: spawn_event_sync", async {
        cache.spawn_event_sync()
    })
    .await;
    r.check("cache: attach_message_store", async {
        cache.attach_message_store(Arc::new(MemoryMessageStore::new(100)))
    })
    .await;

    // ---- queries -----------------------------------------------------------------------------
    let clans = r
        .check("rpc: list_clans", client.list_clans())
        .await
        .unwrap_or_default();
    let clan_desc = clans.into_iter().find(|c| c.clan_id == env.clan.get());
    r.assert(
        "rpc: list_clans contains the test clan",
        clan_desc.is_some(),
        "not listed",
    );
    r.check(
        "rpc: list_channels(clan)",
        client.list_channels(ChannelQuery::clan(env.clan)),
    )
    .await;
    r.check(
        "rpc: list_channels(dms)",
        client.list_channels(ChannelQuery::dms()),
    )
    .await;
    r.check(
        "rpc: list_channels(all)",
        client.list_channels(ChannelQuery::all()),
    )
    .await;
    r.refused("rpc: list_channels_by_user", client.list_channels_by_user())
        .await;
    let in_clan = r
        .check(
            "rpc: list_channels(clan, all types)",
            client.list_channels(ChannelQuery::clan(env.clan)),
        )
        .await
        .unwrap_or_default();
    let of = |types: &[ChannelType]| {
        in_clan
            .iter()
            .find(|c| types.iter().any(|t| t.as_i32() == c.r#type))
            .cloned()
    };
    let voice = of(&[ChannelType::MezonVoice, ChannelType::GmeetVoice]);
    let stream = of(&[ChannelType::Streaming]);
    for kind in [ChannelType::Channel, ChannelType::MezonVoice] {
        let query = ChannelQuery::clan(env.clan).channel_type(kind);
        if let Some(v) = r
            .check(
                &format!("rpc: list_channels(clan, {kind:?})"),
                client.list_channels(query),
            )
            .await
        {
            r.assert(
                &format!("rpc: only {kind:?} channels are returned"),
                v.iter().all(|c| c.r#type == kind.as_i32()),
                "other types present",
            );
        }
    }
    let Some(desc) = r
        .check("rpc: channel_detail", client.channel_detail(env.channel))
        .await
    else {
        panic!("cannot go on without the test channel");
    };
    let channel = Channel::from_desc(desc.clone());
    let target = channel.target().expect("a text channel");
    r.check(
        "rpc: list_channel_voice_users",
        client.list_channel_voice_users(env.clan, None, 10),
    )
    .await;
    let roles = r
        .check("rpc: list_roles", client.list_roles(env.clan))
        .await
        .unwrap_or_default();
    r.check(
        "rpc: list_roles_page",
        client.list_roles_page(env.clan, 5, ""),
    )
    .await;
    r.check(
        "rpc: check_duplicate_clan_name",
        client.check_duplicate_clan_name("mezon-sdk-rs-none"),
    )
    .await;
    r.refused("rpc: list_emojis", client.list_emojis(Some(env.clan)))
        .await;
    r.refused("rpc: list_stickers", client.list_stickers(Some(env.clan)))
        .await;
    r.refused(
        "rpc: notification_channel_setting",
        client.notification_channel_setting(env.channel),
    )
    .await;
    r.refused(
        "rpc: notification_category_setting",
        client.notification_category_setting(desc.category_id),
    )
    .await;
    r.refused(
        "rpc: notification_clan_setting",
        client.notification_clan_setting(env.clan),
    )
    .await;
    r.check("rpc: cdn_signature", client.cdn_signature(env.channel))
        .await;

    // ---- structures --------------------------------------------------------------------------
    match clan_desc {
        Some(d) => {
            let clan = Clan::from_desc(d);
            r.check("clan: join", clan.join(&client)).await;
            r.check("clan: text_channels", clan.text_channels(&client))
                .await;
            r.check("clan: roles", clan.roles(&client)).await;
            r.check("clan: roles_page", clan.roles_page(&client, 5, ""))
                .await;
            r.check("clan: voice_users", clan.voice_users(&client, 10))
                .await;
            r.refused("clan: emojis", clan.emojis(&client)).await;
            r.refused("clan: stickers", clan.stickers(&client)).await;
        }
        None => r.skip("clan: *", "clan not listed"),
    }
    r.check("ops: join_clan", client.join_clan(env.clan)).await;
    let public = desc.channel_private == 0;
    r.check(
        "ops: join_channel",
        client.join_channel(env.clan, env.channel, ChannelType::Channel, public),
    )
    .await;
    r.check("channel: join", channel.join(&client)).await;

    // ---- messages ----------------------------------------------------------------------------
    let mut sent: Vec<(MessageId, bool)> = Vec::new();
    let say = |what: &str| OutgoingMessage::text(format!("e2e {tag}: {what}"));

    let mut first = None;
    if let Some(ack) = r
        .check(
            "msg: send_message (text)",
            client.send_message(&target, &say("text")),
        )
        .await
    {
        let mid = MessageId(ack.message_id);
        sent.push((mid, false));
        first = seen.message(mid, MessageCode::CHAT).await;
        r.assert(
            "event: ChannelMessage echo of own send",
            first.is_some(),
            "not received",
        );
        r.check(
            "msg: update_message",
            client.update_message(&target, mid, &say("text (edited)"), ack.create_time_seconds),
        )
        .await;
        let edited = seen.message(mid, MessageCode::CHAT_UPDATE).await;
        r.assert(
            "event: edit carries the new text",
            edited
                .and_then(|m| m.content().ok())
                .is_some_and(|c| c.to_json().is_ok_and(|j| j.contains("(edited)"))),
            "no edit event or old text",
        );
        r.check("ops: send_typing", client.send_typing(&target, None))
            .await;
        r.check(
            "ops: mark_last_seen",
            client.mark_last_seen(&target, mid, ack.create_time_seconds),
        )
        .await;
        r.check(
            "ops: mark_as_read",
            client.mark_as_read(env.clan, env.channel, desc.category_id),
        )
        .await;
        let me = UserId(env.client_id);
        r.check(
            "ops: set_last_pin (pin)",
            client.set_last_pin(&target, mid, me, 1),
        )
        .await;
        seen.observe(&mut r, "event: LastPinMessageEvent", |e| {
            matches!(e, Event::LastPinMessageEvent(_))
        })
        .await;
        r.check(
            "ops: set_last_pin (unpin)",
            client.set_last_pin(&target, mid, me, 0),
        )
        .await;
        match env.emoji {
            Some(emoji) => {
                r.check(
                    "react: add",
                    client.react(&target, mid, emoji, ":e2e:", me, false),
                )
                .await;
                seen.observe(
                    &mut r,
                    "event: MessageReactionEvent",
                    |e| matches!(e, Event::MessageReactionEvent(x) if x.message_id == mid.get()),
                )
                .await;
                r.check(
                    "react: remove",
                    client.react(&target, mid, emoji, ":e2e:", me, true),
                )
                .await;
            }
            None => r.skip("react: add/remove", "MEZON_E2E_EMOJI_ID not set"),
        }
    }

    // Rich content.
    let mut rich = RichText::new(format!("e2e {tag}: **bold** https://mezon.ai @here"));
    let marked = rich
        .markdown(MarkdownType::from("b"), "**bold**")
        .and_then(|t| t.link("https://mezon.ai"));
    r.assert(
        "msg: RichText markdown + link",
        marked.is_ok(),
        "token not found",
    );
    let embed = InteractiveBuilder::new()
        .title("e2e embed")
        .description("fields, select, radio, date picker")
        .color("#5865F2")
        .field("name", "value", true)
        .input_field("in", "Input", Some("type here"), Default::default(), None)
        .select_field(
            "sel",
            "Select",
            vec![SelectOption::new("A", "a")],
            None,
            None,
        )
        .date_picker_field("date", "Date", None)
        .footer("mezon-sdk-rs", None)
        .timestamp(SystemTime::now())
        .build();
    let buttons = ButtonBuilder::new()
        .add_button("ok", "OK", ButtonStyle::SUCCESS)
        .add_link_button("go", "Open", "https://mezon.ai")
        .build();
    let content = ChannelMessageContent::text(format!("e2e {tag}: embed + buttons"))
        .with_embed(embed)
        .with_row(ActionRow::new(buttons));
    let attachment =
        AttachmentBuilder::new("https://www.rust-lang.org/logos/rust-logo-512x512.png")
            .filename("rust.png")
            .filetype("image/png")
            .size(5_000)
            .dimensions(512, 512)
            .build();
    let mut variants: Vec<(&str, OutgoingMessage, bool)> = vec![
        (
            "msg: send markdown + link",
            OutgoingMessage::from(rich),
            false,
        ),
        (
            "msg: send embed + buttons",
            OutgoingMessage::new(content),
            false,
        ),
    ];
    match attachment {
        Ok(a) => variants.push((
            "msg: send attachment",
            say("attachment").attachment(a),
            true,
        )),
        Err(e) => r.assert("msg: build attachment", false, &e.to_string()),
    }
    if let Some(user) = env.user {
        let mut m = RichText::new(format!("e2e {tag}: hi @tester"));
        match m.mention_user(user, "tester") {
            Ok(_) => variants.push(("msg: send user mention", m.into(), false)),
            Err(e) => r.assert("msg: mention_user", false, &e.to_string()),
        }
    }
    if let Some(role) = roles.first() {
        let mut m = RichText::new(format!("e2e {tag}: hi @role"));
        if m.mention_role(role.id, "role").is_ok() {
            variants.push(("msg: send role mention", m.into(), false));
        }
    }
    let mut hash = RichText::new(format!("e2e {tag}: see #here"));
    if hash.hashtag(env.channel, "here").is_ok() {
        variants.push(("msg: send hashtag", hash.into(), false));
    }
    for (what, message, has_attachment) in &variants {
        if let Some(ack) = r.check(what, client.send_message(&target, message)).await {
            sent.push((MessageId(ack.message_id), *has_attachment));
        }
    }

    // Reply / react / update / delete through the Message structure.
    if let Some(original) = &first {
        r.assert(
            "message: content()",
            original.content().is_ok(),
            "undecodable",
        );
        if let Some(reply) = r
            .check("message: reply", original.reply(&client, say("reply")))
            .await
        {
            sent.push((reply.id(), false));
            let echo = seen.message(reply.id(), MessageCode::CHAT).await;
            r.assert(
                "message: reply carries the reference",
                echo.is_some_and(|m| {
                    m.references()
                        .iter()
                        .any(|x| x.message_ref_id == original.id().get())
                }),
                "no reference in the echo",
            );
            if let Some(emoji) = env.emoji {
                r.check(
                    "message: react",
                    reply.react(&client, emoji, ":e2e:", false),
                )
                .await;
            }
            r.check(
                "message: update",
                reply.update(&client, say("reply (edited)")),
            )
            .await;
            r.check("message: delete", reply.delete(&client)).await;
            let gone = seen.message(reply.id(), MessageCode::CHAT_REMOVE).await;
            r.assert(
                "event: delete is announced",
                gone.is_some(),
                "no CHAT_REMOVE event",
            );
            sent.retain(|(m, _)| *m != reply.id());
        }
        if let Some(user) = env.user {
            r.check(
                "message: reply_ephemeral",
                original.reply_ephemeral(&client, say("ephemeral reply"), &[user]),
            )
            .await;
        }
    }

    // Channel structure and cache.
    if let Some(m) = r
        .check("channel: send", channel.send(&client, &say("channel.send")))
        .await
    {
        sent.push((m.id(), false));
    }
    if let Some(m) = r
        .check("cache: send", cache.send(&channel, &say("cache.send")))
        .await
    {
        sent.push((m.id(), false));
        r.assert(
            "cache: message()",
            cache.message(env.channel, m.id()).is_some(),
            "absent",
        );
        r.check(
            "cache: fetch_message",
            cache.fetch_message(env.channel, m.id()),
        )
        .await;
        if let Some(re) = r
            .check("cache: reply", cache.reply(&m, say("cache.reply")))
            .await
        {
            sent.push((re.id(), false));
        }
        if let Some(u) = r
            .check(
                "cache: update_message",
                cache.update_message(&m, say("cache (edited)")),
            )
            .await
        {
            r.check("cache: delete_message", cache.delete_message(&u))
                .await;
            sent.retain(|(x, _)| *x != u.id());
        }
    }
    r.check("cache: get_clan", cache.get_clan(env.clan)).await;
    r.check("cache: get_channel", cache.get_channel(env.channel))
        .await;
    r.check("cache: clan_channels", cache.clan_channels(env.clan))
        .await;
    r.check(
        "cache: load_clan_channels",
        cache.load_clan_channels(env.clan),
    )
    .await;
    r.check("cache: load_dm_channels", cache.load_dm_channels())
        .await;

    // Ephemeral.
    match env.user {
        Some(user) => {
            // The bot is a second receiver so that it sees what was delivered.
            let to = [user, UserId(env.client_id)];
            for (who, structure) in [("eph", false), ("channel", true)] {
                let text = say(&format!("{who} ephemeral"));
                let ack = if structure {
                    r.check(
                        "channel: send_ephemeral",
                        channel.send_ephemeral(&client, &text, &to),
                    )
                    .await
                } else {
                    r.check("eph: send", client.send_ephemeral(&target, &text, &to))
                        .await
                };
                let Some(ack) = ack else { continue };
                let mid = MessageId(ack.message_id);
                let delivered = seen.message(mid, MessageCode::EPHEMERAL).await;
                r.assert(
                    &format!("{who}: delivered under the returned id"),
                    delivered.is_some(),
                    "no ephemeral event with that id",
                );
                let edit = say(&format!("{who} ephemeral (edited)"));
                if structure {
                    r.check(
                        "channel: update_ephemeral",
                        channel.update_ephemeral(&client, mid, &edit, &to),
                    )
                    .await;
                } else {
                    r.check(
                        "eph: update",
                        client.update_ephemeral(&target, mid, &edit, &to),
                    )
                    .await;
                }
                let edited = seen.message(mid, MessageCode::UPDATE_EPHEMERAL).await;
                r.assert(
                    &format!("{who}: edit delivered"),
                    edited.is_some(),
                    "no update event",
                );
                if structure {
                    r.check(
                        "channel: delete_ephemeral",
                        channel.delete_ephemeral(&client, mid, &to),
                    )
                    .await;
                } else {
                    r.check("eph: delete", client.delete_ephemeral(&target, mid, &to))
                        .await;
                }
                let gone = seen.message(mid, MessageCode::DELETE_EPHEMERAL).await;
                r.assert(
                    &format!("{who}: delete delivered"),
                    gone.is_some(),
                    "no delete event",
                );
            }

            // DMs.
            if let Some(dm) = r
                .check("dm: create_dm_channel", client.create_dm_channel(user))
                .await
            {
                let dm_target = Channel::from_desc(dm).target();
                if let Ok(t) = dm_target
                    && let Some(a) = r
                        .check("dm: send_message", client.send_message(&t, &say("dm")))
                        .await
                {
                    r.check(
                        "dm: delete_message",
                        client.delete_message(&t, MessageId(a.message_id), None, false),
                    )
                    .await;
                }
            }
            let mut u = User::new(user);
            r.check("user: ensure_dm", u.ensure_dm(&client)).await;
            if let Some(m) = r
                .check("user: send_dm", u.send_dm(&client, &say("user.send_dm")))
                .await
            {
                r.check("dm: delete via Message", m.delete(&client)).await;
            }
            r.check("cache: dm_user", cache.dm_user(user)).await;
            if let Some(m) = r
                .check("cache: send_dm", cache.send_dm(user, &say("cache.send_dm")))
                .await
            {
                r.check("cache: delete DM", cache.delete_message(&m)).await;
            }
        }
        None => r.skip("ephemeral + DM", "MEZON_E2E_USER_ID not set"),
    }

    // ---- polls, quick menu, status -----------------------------------------------------------
    let poll = CreatePollRequest {
        channel_id: env.channel.get(),
        clan_id: env.clan.get(),
        question: format!("e2e {tag}?"),
        answers: vec!["yes".into(), "no".into()],
        expire_hours: 1,
        ..Default::default()
    };
    if let Some(p) = r
        .check("poll: create_poll", client.create_poll(&poll))
        .await
    {
        let mid = MessageId(p.message_id);
        r.check(
            "poll: get_poll",
            client.get_poll(p.poll_id, mid, env.channel),
        )
        .await;
        r.check(
            "poll: close_poll",
            client.close_poll(p.poll_id, mid, env.channel),
        )
        .await;
        sent.push((mid, false));
    }
    let menu = QuickMenuAccess {
        clan_id: env.clan.get(),
        channel_id: env.channel.get(),
        menu_name: format!("e2e{tag}"),
        action_msg: "e2e".into(),
        ..Default::default()
    };
    if let Some(m) = r
        .check(
            "menu: add_quick_menu_access",
            client.add_quick_menu_access(menu),
        )
        .await
    {
        r.refused(
            "menu: list_quick_menu_access",
            client.list_quick_menu_access(env.channel, m.menu_type),
        )
        .await;
        r.check(
            "menu: delete_quick_menu_access",
            client.delete_quick_menu_access(m),
        )
        .await;
    }
    r.check(
        "status: update_status",
        client.update_status("mezon-sdk-rs e2e"),
    )
    .await;
    r.check("status: update_status(clear)", client.update_status(""))
        .await;
    let me = UserId(env.client_id);
    r.check(
        "status: set_custom_status",
        client.set_custom_status(env.clan, me, "e2e", 0, false),
    )
    .await;
    seen.observe(&mut r, "event: CustomStatusEvent", |e| {
        matches!(e, Event::CustomStatusEvent(_))
    })
    .await;
    r.check(
        "status: set_custom_status(clear)",
        client.set_custom_status(env.clan, me, "", 0, true),
    )
    .await;

    // ---- voice, streaming, media -------------------------------------------------------------
    match &voice {
        Some(v) => {
            let request = MeetTokenRequest::new(ChannelId(v.channel_id));
            r.check(
                "voice: generate_meet_token",
                client.generate_meet_token(&request),
            )
            .await;
            if enabled("MEZON_E2E_VOICE") {
                let joined = VoiceJoinedEvent {
                    clan_id: env.clan.get(),
                    user_id: env.client_id,
                    voice_channel_id: v.channel_id,
                    participant: "e2e".into(),
                    ..Default::default()
                };
                r.check("voice: send_voice_joined", client.send_voice_joined(joined))
                    .await;
                let left = VoiceLeavedEvent {
                    clan_id: env.clan.get(),
                    voice_channel_id: v.channel_id,
                    voice_user_id: env.client_id,
                    ..Default::default()
                };
                r.check("voice: send_voice_leaved", client.send_voice_leaved(left))
                    .await;
                match var("MEZON_E2E_MEDIA_URL") {
                    Some(url) => {
                        let play = PlayMediaRequest::new(
                            v.meeting_code.clone(),
                            env.client_id.to_string(),
                            "e2e",
                            url,
                            "e2e",
                        );
                        r.check("voice: play_media", client.play_media(&play)).await;
                        let room = Channel::from_desc(v.clone());
                        r.check(
                            "channel: play_media",
                            room.play_media(
                                &client,
                                &play.url,
                                &play.participant_identity,
                                "e2e",
                                "e2e",
                            ),
                        )
                        .await;
                    }
                    None => r.skip("voice: play_media", "MEZON_E2E_MEDIA_URL not set"),
                }
            } else {
                r.skip("voice: joined/leaved/play_media", "set MEZON_E2E_VOICE=1");
            }
        }
        None => r.skip("voice: *", "the clan has no voice channel"),
    }
    match &stream {
        Some(s) => {
            r.check(
                "stream: stream_playback",
                client.stream_playback(ChannelId(s.channel_id), false),
            )
            .await;
        }
        None => r.skip(
            "stream: stream_playback",
            "the clan has no streaming channel",
        ),
    }

    // ---- opt-in mutations --------------------------------------------------------------------
    if enabled("MEZON_E2E_CREATE_CHANNEL") {
        let base = CreateChannelDescRequest {
            clan_id: env.clan.get(),
            category_id: desc.category_id,
            r#type: 1,
            channel_label: format!("e2e-{tag}"),
            ..Default::default()
        };
        // The reference SDKs only create DMs with this call, so try the plausible clan-channel shapes
        // and stop at the first one the gateway accepts.
        let shapes = [
            ("text channel", base.clone()),
            (
                "private text channel",
                CreateChannelDescRequest {
                    channel_private: 1,
                    user_ids: vec![env.client_id],
                    ..base.clone()
                },
            ),
            (
                "thread",
                CreateChannelDescRequest {
                    r#type: 7,
                    parent_id: env.channel.get(),
                    ..base.clone()
                },
            ),
        ];
        let mut created = None;
        for (shape, request) in shapes {
            match client.create_channel(&request).await {
                Ok(c) => {
                    created = Some(shape);
                    r.line("PASS", &format!("admin: create_channel ({shape})"), "");
                    r.line("INFO", "created channel id", &c.channel_id.to_string());
                    break;
                }
                Err(e) => r.line(
                    "INFO",
                    &format!("create_channel ({shape}) refused"),
                    &e.to_string(),
                ),
            }
        }
        if created.is_none() {
            r.line(
                "DENY",
                "admin: create_channel",
                "every clan-channel shape was refused",
            );
        }
        seen.observe(&mut r, "event: ChannelCreatedEvent", |e| {
            matches!(e, Event::ChannelCreatedEvent(_))
        })
        .await;
    } else {
        r.skip(
            "admin: create_channel",
            "set MEZON_E2E_CREATE_CHANNEL=1 (leaves a channel)",
        );
    }
    match id("MEZON_E2E_ROLE_ID").and_then(|i| roles.iter().find(|x| x.id == i)) {
        Some(role) => {
            let request = UpdateRoleRequest {
                role_id: role.id,
                clan_id: env.clan.get(),
                title: Some(role.title.clone()),
                color: Some(role.color.clone()),
                role_icon: Some(role.role_icon.clone()),
                description: Some(role.description.clone()),
                display_online: role.display_online,
                allow_mention: role.allow_mention,
                ..Default::default()
            };
            r.check(
                "admin: update_role (unchanged values)",
                client.update_role(&request),
            )
            .await;
            if let Ok(Some(c)) = cache.get_clan(env.clan).await {
                r.check(
                    "clan: update_role (unchanged values)",
                    c.update_role(&client, request.clone()),
                )
                .await;
            }
        }
        None => r.skip(
            "admin: update_role",
            "set MEZON_E2E_ROLE_ID to a role of the clan",
        ),
    }

    // ---- token -------------------------------------------------------------------------------
    #[cfg(feature = "token")]
    {
        use mezon_sdk::{NonceTag, ProveRequest};
        let me = UserId(env.client_id);
        let key = r
            .check("token: ephemeral_key_pair", async {
                Client::ephemeral_key_pair()
            })
            .await;
        let address = r
            .check("token: mmn_address", async { Client::mmn_address(me) })
            .await;
        r.check(
            "token: current_nonce",
            client.current_nonce(me, NonceTag::Latest),
        )
        .await;
        if let (Some(key), Some(address), Some(session)) = (key, address, client.session()) {
            let prove = ProveRequest::new(
                env.client_id.to_string(),
                &key,
                session.id_token().clone(),
                &address,
            );
            r.check("token: zk_proof", client.zk_proof(&prove)).await;
        }
        match (id("MEZON_E2E_SEND_TOKEN"), env.user) {
            (Some(amount), Some(user)) => {
                let tx = r
                    .check(
                        "token: send_token",
                        client.send_token(user, u64::try_from(amount).unwrap(), Some("e2e")),
                    )
                    .await;
                if let Some(tx) = tx {
                    r.assert("token: transaction accepted", tx.ok, &tx.error);
                }
                // A second transfer through the full request form, after the first is picked up.
                tokio::time::sleep(Duration::from_secs(5)).await;
                let request = mezon_sdk::SendTokenRequest::new(
                    user.get().to_string(),
                    u64::try_from(amount).unwrap(),
                )
                .note("e2e request");
                if let Some(tx) = r
                    .check(
                        "token: send_token_request",
                        client.send_token_request(&request),
                    )
                    .await
                {
                    r.assert("token: request accepted", tx.ok, &tx.error);
                }
            }
            _ => r.skip(
                "token: send_token",
                "set MEZON_E2E_SEND_TOKEN=<amount> (real transfer)",
            ),
        }
    }

    // ---- agent SSE ---------------------------------------------------------------------------
    r.check("agent: connect_ai_agent_sse", async {
        client.connect_ai_agent_sse()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    r.check("agent: disconnect_ai_agent_sse", async {
        client.disconnect_ai_agent_sse().await;
        Ok(())
    })
    .await;
    let _ = SseState::Idle;

    // ---- local accessors and cache bookkeeping, on live data ----------------------------------
    r.assert(
        "channel: accessors",
        channel.id() == env.channel
            && channel.clan_id() == env.clan
            && !channel.name().is_empty()
            && channel.channel_type() == Some(ChannelType::Channel)
            && channel.desc().channel_id == env.channel.get()
            && channel.clone().into_desc().channel_id == env.channel.get()
            && channel.is_private() == (desc.channel_private != 0)
            && channel.dm_peer().is_none(),
        "unexpected values",
    );
    r.line(
        "INFO",
        "channel: kind, parent, category, meeting code",
        &format!(
            "{:?}, {:?}, {:?} {:?}, {:?}",
            channel.kind(),
            channel.parent_id(),
            channel.category_id(),
            channel.category_name(),
            channel.meeting_code()
        ),
    );
    if let Some(c) = cache.get_clan(env.clan).await.ok().flatten() {
        r.assert(
            "clan: accessors",
            c.id() == env.clan
                && !c.name().is_empty()
                && c.desc().clan_id == env.clan.get()
                && c.clone().into_desc().clan_id == env.clan.get(),
            "unexpected values",
        );
        r.line(
            "INFO",
            "clan: welcome channel",
            &format!("{:?}", c.welcome_channel_id()),
        );
    } else {
        r.assert("clan: accessors", false, "clan not cached");
    }
    if let Some(m) = &first {
        let raw = m.raw();
        r.assert(
            "message: accessors",
            m.channel_id() == env.channel
                && m.clan_id() == env.clan
                && m.sender_id() == UserId(env.client_id)
                && m.code() == MessageCode::CHAT
                && m.mode() == target.mode.as_i32()
                && m.is_public() == target.is_public
                && m.create_time_seconds() == raw.create_time_seconds
                && m.update_time_seconds() == raw.update_time_seconds
                && m.topic_id().is_none()
                && m.mentions().is_empty()
                && m.attachments().is_empty()
                && !m.has_attachments()
                && m.reactions().is_empty()
                && m.sender().id == UserId(env.client_id)
                && m.target().is_ok_and(|x| x.channel_id == env.channel)
                && m.reply_reference()
                    .is_ok_and(|x| x.message_ref_id == m.id().get()),
            "unexpected values",
        );
        let user = User::from_message(raw);
        let mut merged = User::new(user.id);
        merged.merge(&user);
        merged.merge_message(raw);
        r.assert(
            "user: from_message, merge, name, avatar_url",
            merged.name() == user.name() && merged.avatar_url() == user.avatar_url(),
            "merge lost data",
        );
        cache.upsert_user(user.clone());
        r.assert(
            "cache: upsert_user, user",
            cache.user(user.id).is_some(),
            "absent",
        );
        r.check("cache: get_user", cache.get_user(user.id)).await;
        cache.invalidate_user(user.id);
        r.assert(
            "cache: invalidate_user",
            cache.user(user.id).is_none(),
            "still there",
        );

        cache.insert_message(m.clone());
        r.assert(
            "cache: insert_message, channel_messages",
            cache
                .channel_messages(env.channel)
                .iter()
                .any(|x| x.id() == m.id()),
            "absent",
        );
        cache.invalidate_message(env.channel, m.id());
        r.assert(
            "cache: invalidate_message",
            cache.message(env.channel, m.id()).is_none(),
            "still there",
        );
        cache.observe_message(raw);
        r.assert(
            "cache: observe_message",
            cache.message(env.channel, m.id()).is_some(),
            "absent",
        );
        cache.apply_event(&Event::ChannelMessage(Arc::new(raw.clone())));
    }
    if let Ok(send) = say("from_send").to_send(&target) {
        let ack = ChannelMessageAck {
            channel_id: env.channel.get(),
            message_id: 1,
            create_time_seconds: 2,
            ..Default::default()
        };
        let built = Message::from_send(&ack, &send, UserId(env.client_id));
        let filled = built.clone().fill_times_from(&built);
        r.assert(
            "message: from_send, fill_times_from",
            filled.id() == MessageId(1),
            "wrong id",
        );
    }
    if let Some(user) = env.user {
        let mut u = User::new(user);
        r.assert(
            "user: dm_target before ensure_dm",
            u.dm_target().is_none(),
            "unexpected",
        );
        if r.check("user: ensure_dm (again)", u.ensure_dm(&client))
            .await
            .is_some()
        {
            r.assert("user: dm_target", u.dm_target().is_some(), "none");
        }
    }
    cache.insert_channel(channel.clone());
    r.assert(
        "cache: insert_channel, channel",
        cache.channel(env.channel).is_some(),
        "absent",
    );
    cache.invalidate_channel(env.channel);
    r.assert(
        "cache: invalidate_channel",
        cache.channel(env.channel).is_none(),
        "still there",
    );
    r.check(
        "cache: get_channel refetches",
        cache.get_channel(env.channel),
    )
    .await;
    if let Some(c) = cache.clan(env.clan) {
        cache.invalidate_clan(env.clan);
        r.assert(
            "cache: invalidate_clan",
            cache.clan(env.clan).is_none(),
            "still there",
        );
        cache.insert_clan(c);
        r.assert(
            "cache: insert_clan, clan",
            cache.clan(env.clan).is_some(),
            "absent",
        );
    }
    r.assert(
        "cache: client, len",
        cache.client().config().client_id.get() == env.client_id && cache.len().1 > 0,
        "empty",
    );
    cache.detach_message_store();
    cache.clear();
    r.assert(
        "cache: detach_message_store, clear",
        cache.len() == (0, 0, 0),
        "not empty",
    );
    let small = Cache::with_config(
        client.clone(),
        CacheConfig::default()
            .capacity(10)
            .ttl(Duration::from_secs(60))
            .messages_per_channel(5),
    );
    r.check(
        "cache: with_config + get_channel",
        small.get_channel(env.channel),
    )
    .await;
    small.close().await;

    // ---- raw escape hatches ------------------------------------------------------------------
    let ping = Envelope {
        message: Some(envelope::Message::Ping(Default::default())),
        ..Default::default()
    };
    if let Some(pong) = r
        .check(
            "raw: request_envelope(ping)",
            client.request_envelope(ping, None),
        )
        .await
    {
        r.assert(
            "raw: pong",
            matches!(pong.message, Some(envelope::Message::Pong(_))),
            "not a pong",
        );
    }
    r.check(
        "raw: api_request",
        client.api_request("ListClanDescs", Default::default(), None),
    )
    .await;

    // ---- interactive: needs a person in the channel -------------------------------------------
    if enabled("MEZON_E2E_INTERACTIVE") {
        const HUMAN: Duration = Duration::from_secs(120);
        let row = ButtonBuilder::new()
            .add_button("e2e-button", "CLICK ME", ButtonStyle::SUCCESS)
            .build();
        let select = MessageComponent::select(
            "e2e-select",
            SelectProps::new(
                vec![SelectOption::new("A", "a"), SelectOption::new("B", "b")],
                None,
            ),
        );
        let content = ChannelMessageContent::text(format!(
            "e2e {tag}: within 2 minutes 1) click the button 2) pick an option 3) send any message here"
        ))
        .with_row(ActionRow::new(row))
        .with_row(ActionRow::new(vec![select]));
        if let Some(ack) = r
            .check(
                "interactive: send prompt",
                client.send_message(&target, &OutgoingMessage::new(content)),
            )
            .await
        {
            let mid = MessageId(ack.message_id);
            sent.push((mid, false));
            eprintln!("[e2e] >>> waiting for you in the test channel <<<");
            // Button clicks and, as observed live, dropdown picks both arrive as
            // MessageButtonClicked, told apart by the component id.
            let click_on = |component: &'static str| {
                move |e: &Event| match e {
                    Event::MessageButtonClicked(c)
                        if c.message_id == mid.get() && c.button_id == component =>
                    {
                        Some(c.extra_data.clone())
                    }
                    _ => None,
                }
            };
            let click = seen.find_within(HUMAN, click_on("e2e-button")).await;
            r.assert("event: button click", click.is_some(), "none");
            let picked = seen.find_within(HUMAN, click_on("e2e-select")).await;
            r.line(
                "INFO",
                "dropdown value (extra_data)",
                &format!("{picked:?}"),
            );
            r.assert("event: dropdown pick", picked.is_some(), "none");
            let me = env.client_id;
            let incoming = seen
                .find_within(HUMAN, |e| match e {
                    Event::ChannelMessage(m)
                        if m.channel_id == env.channel.get()
                            && m.sender_id != me
                            && m.message_id > mid.get() =>
                    {
                        Some(Message::new((**m).clone()))
                    }
                    _ => None,
                })
                .await;
            r.assert("event: message from a person", incoming.is_some(), "none");
            if let Some(m) = incoming
                && let Some(reply) = r
                    .check(
                        "interactive: reply to the person",
                        m.reply(&client, say("got it")),
                    )
                    .await
            {
                sent.push((reply.id(), false));
            }
        }
    } else {
        r.skip(
            "interactive: button, dropdown, incoming message",
            "set MEZON_E2E_INTERACTIVE=1",
        );
    }

    // ---- cleanup -----------------------------------------------------------------------------
    for (mid, has_attachment) in sent {
        r.check(
            "cleanup: delete_message",
            client.delete_message(&target, mid, None, has_attachment),
        )
        .await;
    }
    r.refused(
        "ops: leave_channel",
        client.leave_channel(env.clan, env.channel, ChannelType::Channel, public),
    )
    .await;
    r.refused("channel: leave", channel.leave(&client)).await;
    let called = *callbacks.lock().unwrap();
    r.assert(
        "event: on_event handler was called",
        called > 0,
        "never called",
    );
    cache.close().await;
    client.shutdown().await;
    let closed = *client.connection_state().borrow() != ConnectionState::Connected;
    r.assert("socket: shutdown", closed, "still connected");

    // ---- TCP transport -----------------------------------------------------------------------
    let tcp = Client::new(config(&env, TransportKind::Tcp)).expect("client");
    if r.check("tcp: connect", tcp.connect()).await.is_some() {
        r.check("tcp: list_clans", tcp.list_clans()).await;
        r.check("tcp: join_clan", tcp.join_clan(env.clan)).await;
        if let Some(a) = r
            .check("tcp: send_message", tcp.send_message(&target, &say("tcp")))
            .await
        {
            r.check(
                "tcp: delete_message",
                tcp.delete_message(&target, MessageId(a.message_id), None, false),
            )
            .await;
        }
    }
    tcp.shutdown().await;

    let failed = r.failed;
    r.line("----", &format!("{failed} failed check(s)"), "");
    assert_eq!(failed, 0, "see target/tmp/e2e-report.txt");
}
