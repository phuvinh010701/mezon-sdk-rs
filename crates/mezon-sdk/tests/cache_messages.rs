//! The per-channel message cache of `Cache` and its optional `MessageStore` sink, against the mock gateway.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

mod support;

use std::sync::{Arc, Mutex};

use mezon_protocol::api::{ChannelDescList, ChannelDescription, ChannelMessage};
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{ChannelMessageAck, ChannelMessageUpdate, Envelope};
use mezon_sdk::cache::{Cache, CacheConfig};
use mezon_sdk::message::OutgoingMessage;
use mezon_sdk::store::{MemoryMessageStore, MessageStore};
use mezon_sdk::structures::{Channel, Message};
use mezon_sdk::{ChannelId, ClanId, Client, Error, Event, MessageId, UserId};
use prost::Message as _;
use support::{Gateway, raw_frame};

type Seen = Arc<Mutex<Vec<(String, Vec<u8>)>>>;
type Api = Arc<dyn Fn(&str, &[u8]) -> Vec<u8> + Send + Sync>;

fn reply(e: &Envelope, m: Msg) -> Vec<u8> {
    Envelope {
        cid: e.cid,
        message: Some(m),
    }
    .encode_to_vec()
}

/// Sends are acked with message id 500 + n and create time 1000 + n.
async fn setup(api: Api) -> (Gateway, Client, Seen) {
    let gw = Gateway::start().await;
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    let n = Arc::new(Mutex::new(0_i64));
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ApiRequestEvent(r)) => {
                s2.lock()
                    .unwrap()
                    .push((r.api_name.clone(), r.body.to_vec()));
                vec![raw_frame(
                    u16::try_from(e.cid).unwrap(),
                    0xFF,
                    &api(&r.api_name, &r.body),
                )]
            }
            Some(Msg::ChannelMessageSend(m)) => {
                let mut n = n.lock().unwrap();
                *n += 1;
                vec![reply(
                    e,
                    Msg::ChannelMessageAck(ChannelMessageAck {
                        channel_id: m.channel_id,
                        message_id: 500 + *n,
                        create_time_seconds: 1000 + u32::try_from(*n).unwrap(),
                        ..Default::default()
                    }),
                )]
            }
            Some(Msg::ChannelJoin(j)) => vec![reply(e, Msg::ChannelJoin(*j))],
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    (gw, c, seen)
}

fn text_channel() -> Channel {
    Channel::from_desc(ChannelDescription {
        clan_id: 1,
        channel_id: 2,
        r#type: 1,
        ..Default::default()
    })
}

fn received(id: i64, code: i32, content: &str, create: u32) -> Event {
    Event::ChannelMessage(Arc::new(ChannelMessage {
        clan_id: 1,
        channel_id: 2,
        message_id: id,
        sender_id: 20,
        username: "bob".into(),
        code,
        content: content.into(),
        create_time_seconds: create,
        mode: 2,
        is_public: true,
        ..Default::default()
    }))
}

#[tokio::test]
async fn sent_messages_are_cached_and_edits_get_the_create_time_from_the_cache() {
    let (_gw, c, seen) = setup(Arc::new(|_, _| vec![])).await;
    let cache = Cache::new(c.clone());
    let sent = cache
        .send(&text_channel(), &OutgoingMessage::text("working"))
        .await
        .unwrap();
    assert_eq!(
        (sent.id(), sent.create_time_seconds()),
        (MessageId(501), 1001)
    );
    assert_eq!(
        cache.message(ChannelId(2), MessageId(501)),
        Some(sent.clone())
    );

    // A handle that does not know the create time (e.g. rebuilt from ids) still edits correctly.
    let bare = Message::new(ChannelMessage {
        clan_id: 1,
        channel_id: 2,
        message_id: 501,
        mode: 2,
        is_public: true,
        ..Default::default()
    });
    let edited = cache
        .update_message(&bare, OutgoingMessage::text("done"))
        .await
        .unwrap();
    let body = seen.lock().unwrap()[0].clone();
    assert_eq!(body.0, "UpdateChannelMessage");
    let u = ChannelMessageUpdate::decode(&body.1[..]).unwrap();
    assert_eq!((u.message_id, u.create_time_seconds), (501, 1001));
    assert_eq!(edited.create_time_seconds(), 1001);
    let cached = cache.message(ChannelId(2), MessageId(501)).unwrap();
    assert_eq!(cached.content().unwrap().text.as_deref(), Some("done"));

    // Replies are cached too; delete drops from the cache.
    let r = cache
        .reply(&cached, OutgoingMessage::text("reply"))
        .await
        .unwrap();
    assert_eq!(r.references()[0].message_ref_id, 501);
    assert_eq!(
        cache
            .channel_messages(ChannelId(2))
            .iter()
            .map(Message::id)
            .collect::<Vec<_>>(),
        [MessageId(502), MessageId(501)]
    );
    cache.delete_message(&r).await.unwrap();
    assert_eq!(cache.message(ChannelId(2), MessageId(502)), None);
    c.shutdown().await;
}

#[tokio::test]
async fn received_messages_follow_chat_update_and_remove_codes() {
    let (_gw, c, _) = setup(Arc::new(|n, _| panic!("{n}"))).await;
    let cache = Cache::new(c.clone());
    cache.apply_event(&received(10, 0, r#"{"t":"a"}"#, 777));
    assert_eq!(
        cache
            .message(ChannelId(2), MessageId(10))
            .unwrap()
            .create_time_seconds(),
        777
    );
    assert_eq!(cache.user(UserId(20)).unwrap().username, "bob");
    // An edit event without a create time keeps the original one.
    cache.apply_event(&received(10, 1, r#"{"t":"b"}"#, 0));
    let m = cache.message(ChannelId(2), MessageId(10)).unwrap();
    assert_eq!(
        (
            m.content().unwrap().text.as_deref(),
            m.create_time_seconds()
        ),
        (Some("b"), 777)
    );
    // Reconnects clear entity state but keep message history.
    cache.apply_event(&Event::Connected { reconnect: true });
    assert!(cache.message(ChannelId(2), MessageId(10)).is_some());
    cache.apply_event(&received(10, 2, "", 0));
    assert_eq!(cache.message(ChannelId(2), MessageId(10)), None);
    c.shutdown().await;
}

#[tokio::test]
async fn messages_per_channel_is_a_bound_and_zero_disables_the_message_cache() {
    let (_gw, c, _) = setup(Arc::new(|n, _| panic!("{n}"))).await;
    let cache = Cache::with_config(c.clone(), CacheConfig::default().messages_per_channel(2));
    for id in 1..=3 {
        cache.apply_event(&received(id, 0, r#"{"t":"x"}"#, 1));
    }
    assert_eq!(cache.message(ChannelId(2), MessageId(1)), None);
    assert_eq!(cache.channel_messages(ChannelId(2)).len(), 2);
    // A deleted channel drops its messages.
    cache.apply_event(&Event::ChannelDeletedEvent(
        mezon_protocol::rtapi::ChannelDeletedEvent {
            channel_id: 2,
            ..Default::default()
        }
        .into(),
    ));
    assert!(cache.channel_messages(ChannelId(2)).is_empty());

    let off = Cache::with_config(c.clone(), CacheConfig::default().messages_per_channel(0));
    off.apply_event(&received(1, 0, r#"{"t":"x"}"#, 1));
    assert!(off.message(ChannelId(2), MessageId(1)).is_none());
    assert!(
        off.fetch_message(ChannelId(2), MessageId(1))
            .await
            .unwrap()
            .is_none()
    );
    c.shutdown().await;
}

#[tokio::test]
async fn an_attached_store_receives_writes_and_backs_fetch_message() {
    let (_gw, c, _) = setup(Arc::new(|_, _| vec![])).await;
    let cache = Cache::new(c.clone());
    let store = Arc::new(MemoryMessageStore::new(100));
    cache.attach_message_store(store.clone()).unwrap();
    for id in 1..=3 {
        cache.apply_event(&received(id, 0, r#"{"t":"x"}"#, 5));
    }
    cache.apply_event(&received(2, 2, "", 0)); // removal reaches the store too
    let sent = cache
        .send(&text_channel(), &OutgoingMessage::text("mine"))
        .await
        .unwrap();
    cache.close().await; // drains the queued writes
    assert_eq!(store.len(), 3);
    assert!(
        store
            .get(ChannelId(2), MessageId(2))
            .await
            .unwrap()
            .is_none()
    );
    let recent: Vec<i64> = store
        .recent(ChannelId(2), 10)
        .await
        .unwrap()
        .iter()
        .map(|m| m.message_id)
        .collect();
    assert_eq!(recent, [sent.id().get(), 3, 1]);

    // After the in-memory cache is gone, fetch_message falls back to the store and re-caches.
    cache.clear();
    assert!(cache.message(ChannelId(2), MessageId(3)).is_none());
    let m = cache
        .fetch_message(ChannelId(2), MessageId(3))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m.create_time_seconds(), 5);
    assert!(cache.message(ChannelId(2), MessageId(3)).is_some());
    assert!(
        cache
            .fetch_message(ChannelId(2), MessageId(99))
            .await
            .unwrap()
            .is_none()
    );

    assert!(matches!(
        cache.attach_message_store(store),
        Err(Error::Closed)
    ));
    c.shutdown().await;
}

#[tokio::test]
async fn the_sync_task_feeds_the_store_from_pushed_events() {
    let (gw, c, _) = setup(Arc::new(|_, _| vec![])).await;
    let cache = Cache::new(c.clone());
    let store = Arc::new(MemoryMessageStore::new(100));
    cache.attach_message_store(store.clone()).unwrap();
    cache.spawn_event_sync().unwrap();
    let mut events = c.events();
    gw.ws.push(&Envelope {
        cid: 0,
        message: Some(Msg::ChannelMessage(ChannelMessage {
            channel_id: 2,
            message_id: 44,
            mode: 2,
            ..Default::default()
        })),
    });
    // Wait until our own subscriber saw it, then give the sync task a moment.
    while !matches!(events.next().await, Some(Event::ChannelMessage(_))) {}
    for _ in 0..100 {
        if cache.message(ChannelId(2), MessageId(44)).is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    cache.close().await;
    assert!(
        store
            .get(ChannelId(2), MessageId(44))
            .await
            .unwrap()
            .is_some()
    );
    c.shutdown().await;
}

#[tokio::test]
async fn dm_channels_are_loaded_once_and_send_dm_uses_them() {
    let api: Api = Arc::new(|name, _| match name {
        "ListChannelDescs" => ChannelDescList {
            channeldesc: vec![
                ChannelDescription {
                    channel_id: 700,
                    r#type: 3,
                    user_ids: vec![42],
                    usernames: vec!["alice".into()],
                    ..Default::default()
                },
                // filtered like TS: no user ids / no channel id
                ChannelDescription {
                    channel_id: 701,
                    r#type: 3,
                    ..Default::default()
                },
                ChannelDescription {
                    r#type: 3,
                    user_ids: vec![43],
                    ..Default::default()
                },
            ],
        }
        .encode_to_vec(),
        other => panic!("{other}"),
    });
    let (_gw, c, seen) = setup(api).await;
    let cache = Cache::new(c.clone());
    let dms = cache.load_dm_channels().await.unwrap();
    assert_eq!(dms.len(), 1);
    assert_eq!(dms[&UserId(42)], ChannelId(700));
    let alice = cache.user(UserId(42)).unwrap();
    assert_eq!(
        (alice.username.as_str(), alice.dm_channel_id),
        ("alice", Some(ChannelId(700)))
    );
    assert!(cache.channel(ChannelId(700)).is_some());

    let sent = cache
        .send_dm(UserId(42), &OutgoingMessage::text("hi"))
        .await
        .unwrap();
    assert_eq!(sent.channel_id(), ChannelId(700));
    assert_eq!(sent.clan_id(), ClanId(0));
    assert!(cache.message(ChannelId(700), sent.id()).is_some());
    // No CreateChannelDesc: the listed DM was reused.
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|s| s.0 == "ListChannelDescs")
    );
    c.shutdown().await;
}

#[tokio::test]
async fn clan_channels_lists_once_until_cleared() {
    let api: Api = Arc::new(|name, _| match name {
        "ListChannelDescs" => ChannelDescList {
            channeldesc: vec![
                ChannelDescription {
                    clan_id: 1,
                    channel_id: 2,
                    r#type: 1,
                    ..Default::default()
                },
                ChannelDescription::default(),
            ],
        }
        .encode_to_vec(),
        other => panic!("{other}"),
    });
    let (_gw, c, seen) = setup(api).await;
    let cache = Cache::new(c.clone());
    assert_eq!(cache.clan_channels(ClanId(1)).await.unwrap().len(), 1);
    assert_eq!(cache.clan_channels(ClanId(1)).await.unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap().len(), 1);
    cache.clear();
    assert_eq!(cache.clan_channels(ClanId(1)).await.unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap().len(), 2);
    c.shutdown().await;
}

#[tokio::test]
async fn ephemeral_messages_never_enter_the_history() {
    let c = Client::new(
        mezon_sdk::Config::builder()
            .client_id(UserId(1))
            .api_key(String::from("k"))
            .build()
            .unwrap(),
    )
    .unwrap();
    let cache = Cache::new(c);
    for code in [12, 14, 15] {
        cache.observe_message(&ChannelMessage {
            channel_id: 2,
            message_id: 3,
            code,
            ..Default::default()
        });
    }
    assert!(cache.message(ChannelId(2), MessageId(3)).is_none());
}
