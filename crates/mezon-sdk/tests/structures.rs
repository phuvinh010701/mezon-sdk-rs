//! Structures (Message/Channel/User/Clan) and the fetch-through cache against the mock gateway.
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
use std::time::Duration;

use mezon_protocol::api::{
    ChannelDescList, ChannelDescription, ChannelMessage, ClanDesc, ClanDescList, MessageAttachment,
    MessageAttachmentList,
};
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{
    ChannelCreatedEvent, ChannelDeletedEvent, ChannelMessageAck, ChannelMessageRemove,
    ChannelMessageUpdate, ChannelUpdatedEvent, ClanUpdatedEvent, Envelope, UserChannelAdded,
    UserChannelRemoved, UserClanRemoved, UserProfileRedis, UserProfileUpdatedEvent,
};
use mezon_sdk::cache::{Cache, CacheConfig};
use mezon_sdk::message::OutgoingMessage;
use mezon_sdk::structures::{Channel, ChannelKind, Clan, Message, User};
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

/// Connected gateway: API calls answered by `api`, sends acked with message id 99, joins/reactions echoed.
async fn setup(api: Api) -> (Gateway, Client, Seen) {
    let gw = Gateway::start().await;
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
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
            Some(Msg::ChannelMessageSend(m)) => vec![reply(
                e,
                Msg::ChannelMessageAck(ChannelMessageAck {
                    channel_id: m.channel_id,
                    message_id: 99,
                    ..Default::default()
                }),
            )],
            Some(Msg::ChannelJoin(j)) => vec![reply(e, Msg::ChannelJoin(*j))],
            Some(Msg::MessageReactionEvent(r)) => {
                vec![reply(e, Msg::MessageReactionEvent(r.clone()))]
            }
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    (gw, c, seen)
}

fn api_names(seen: &Seen) -> Vec<String> {
    seen.lock().unwrap().iter().map(|s| s.0.clone()).collect()
}

/// The next client envelope that is not a ping, a join or an API request.
async fn next_op(gw: &Gateway) -> Msg {
    loop {
        match gw.ws.next_request().await.message {
            Some(Msg::ChannelJoin(_) | Msg::ApiRequestEvent(_)) | None => {}
            Some(m) => return m,
        }
    }
}

fn incoming() -> Message {
    Message::new(ChannelMessage {
        clan_id: 1,
        channel_id: 2,
        message_id: 10,
        sender_id: 20,
        username: "bob".into(),
        display_name: "Bob".into(),
        avatar: "a.png".into(),
        clan_avatar: "clan.png".into(),
        content: r#"{"t":"hi"}"#.into(),
        mode: 2,
        is_public: true,
        topic_id: 33,
        create_time_seconds: 1000,
        attachments: MessageAttachmentList {
            attachments: vec![MessageAttachment {
                url: "u".into(),
                ..Default::default()
            }],
        }
        .encode_to_vec()
        .into(),
        ..Default::default()
    })
}

#[tokio::test]
async fn message_reply_references_the_original_and_stays_in_its_topic() {
    let (gw, c, _) = setup(Arc::new(|n, _| panic!("{n}"))).await;
    let msg = incoming();
    let sent = msg.reply(&c, OutgoingMessage::text("ok")).await.unwrap();
    assert_eq!(
        (sent.id(), sent.channel_id(), sent.topic_id()),
        (MessageId(99), ChannelId(2), Some(MessageId(33)))
    );
    assert_eq!(sent.sender_id(), c.session().unwrap().user_id);
    assert_eq!(sent.references()[0].message_ref_id, 10);
    assert_eq!(sent.content().unwrap().text.as_deref(), Some("ok"));
    let Msg::ChannelMessageSend(send) = next_op(&gw).await else {
        panic!()
    };
    assert_eq!(
        (send.clan_id, send.channel_id, send.mode, send.is_public),
        (1, 2, 2, true)
    );
    assert_eq!(
        (send.content.as_str(), send.topic_id),
        (r#"{"t":"ok"}"#, 33)
    );
    let r = &send.references[0];
    assert_eq!((r.message_ref_id, r.message_sender_id), (10, 20));
    assert_eq!(r.message_sender_username, "Bob"); // no clan nick -> display name
    assert_eq!(r.message_sender_avatar, "clan.png"); // clan avatar wins
    assert_eq!(r.message_sender_display_name, "Bob");
    assert_eq!(r.content, r#"{"t":"hi"}"#);
    assert!(r.has_attachment);
    c.shutdown().await;
}

#[tokio::test]
async fn message_update_delete_and_react_target_the_original() {
    let (gw, c, seen) = setup(Arc::new(|_, _| vec![])).await;
    let msg = incoming();
    let edited = msg
        .update(&c, OutgoingMessage::text("edited"))
        .await
        .unwrap();
    assert_eq!(edited.content().unwrap().text.as_deref(), Some("edited"));
    assert_eq!(
        (edited.id(), edited.create_time_seconds()),
        (MessageId(10), 1000)
    );
    assert!(!edited.has_attachments()); // the edit carried none
    assert_eq!(msg.content().unwrap().text.as_deref(), Some("hi")); // the original value is untouched
    msg.delete(&c).await.unwrap();
    msg.react(&c, 7, ":+1:", false).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0].0, "UpdateChannelMessage");
    let u = ChannelMessageUpdate::decode(&seen[0].1[..]).unwrap();
    assert_eq!(
        (
            u.message_id,
            u.channel_id,
            u.create_time_seconds,
            u.topic_id
        ),
        (10, 2, 1000, 33)
    );
    assert!(u.is_update_msg_topic);
    assert_eq!(seen[1].0, "DeleteChannelMessage");
    let d = ChannelMessageRemove::decode(&seen[1].1[..]).unwrap();
    assert_eq!((d.message_id, d.topic_id, d.has_attachment), (10, 33, true));
    let react = loop {
        if let Msg::MessageReactionEvent(r) = next_op(&gw).await {
            break r;
        }
    };
    assert_eq!(
        (
            react.message_id,
            react.emoji_id,
            react.message_sender_id,
            react.action
        ),
        (10, 7, 20, false)
    );
    c.shutdown().await;
}

#[test]
fn message_targets_follow_the_stream_mode() {
    let dm = Message::new(ChannelMessage {
        channel_id: 5,
        message_id: 1,
        mode: 4,
        ..Default::default()
    });
    let t = dm.target().unwrap();
    assert_eq!(
        (t.clan_id, t.mode.as_i32(), t.is_public),
        (ClanId(0), 4, false)
    );
    let odd = Message::new(ChannelMessage {
        channel_id: 5,
        mode: 42,
        ..Default::default()
    });
    assert!(matches!(odd.target(), Err(Error::Protocol(_))));
    let mut nick = ChannelMessage {
        sender_id: 1,
        username: "u".into(),
        clan_nick: "n".into(),
        ..Default::default()
    };
    assert_eq!(Message::new(nick.clone()).sender().name(), "n");
    nick.clan_nick.clear();
    assert_eq!(Message::new(nick).sender().name(), "u");
    assert!(!Message::new(ChannelMessage::default()).has_attachments());
}

#[tokio::test]
async fn channel_send_uses_the_channel_mode_and_rejects_unsendable_types() {
    let (gw, c, _) = setup(Arc::new(|n, _| panic!("{n}"))).await;
    let thread = Channel::from_desc(ChannelDescription {
        clan_id: 1,
        channel_id: 8,
        r#type: 7,
        channel_private: 1,
        ..Default::default()
    });
    assert_eq!(thread.kind(), ChannelKind::Thread);
    thread.send(&c, &OutgoingMessage::text("x")).await.unwrap();
    let Msg::ChannelMessageSend(s) = next_op(&gw).await else {
        panic!()
    };
    assert_eq!((s.channel_id, s.mode, s.is_public), (8, 6, false));
    let forum = Channel::from_desc(ChannelDescription {
        channel_id: 9,
        r#type: 5,
        ..Default::default()
    });
    assert!(matches!(
        forum.send(&c, &OutgoingMessage::text("x")).await,
        Err(Error::InvalidInput(_))
    ));
    c.shutdown().await;
}

#[tokio::test]
async fn user_send_dm_creates_the_dm_once() {
    let (gw, c, seen) = setup(Arc::new(|name, _| {
        assert_eq!(name, "CreateChannelDesc");
        ChannelDescription {
            channel_id: 900,
            r#type: 3,
            user_ids: vec![42],
            ..Default::default()
        }
        .encode_to_vec()
    }))
    .await;
    let mut user = User::new(UserId(42));
    user.send_dm(&c, &OutgoingMessage::text("1")).await.unwrap();
    user.send_dm(&c, &OutgoingMessage::text("2")).await.unwrap();
    assert_eq!(user.dm_channel_id, Some(ChannelId(900)));
    assert_eq!(api_names(&seen), ["CreateChannelDesc"]);
    for _ in 0..2 {
        let Msg::ChannelMessageSend(s) = next_op(&gw).await else {
            panic!()
        };
        assert_eq!(
            (s.clan_id, s.channel_id, s.mode, s.is_public),
            (0, 900, 4, false)
        );
    }
    c.shutdown().await;
}

#[test]
fn clan_and_channel_apply_their_update_events() {
    let mut clan = Clan::from_desc(ClanDesc {
        clan_id: 1,
        clan_name: "old".into(),
        ..Default::default()
    });
    clan.apply_update(&ClanUpdatedEvent {
        clan_id: 2,
        clan_name: "other".into(),
        ..Default::default()
    });
    assert_eq!(clan.name(), "old");
    clan.apply_update(&ClanUpdatedEvent {
        clan_id: 1,
        clan_name: "new".into(),
        welcome_channel_id: 5,
        ..Default::default()
    });
    assert_eq!(
        (clan.name(), clan.welcome_channel_id()),
        ("new", Some(ChannelId(5)))
    );

    let mut ch = Channel::from_desc(ChannelDescription {
        channel_id: 3,
        clan_name: "keep".into(),
        r#type: 1,
        ..Default::default()
    });
    ch.apply_update(&ChannelUpdatedEvent {
        channel_id: 3,
        channel_label: "renamed".into(),
        channel_private: true,
        ..Default::default()
    });
    assert_eq!(
        (
            ch.name(),
            ch.is_private(),
            ch.desc().clan_name.as_str(),
            ch.kind()
        ),
        ("renamed", true, "keep", ChannelKind::Text)
    );
    ch.apply_update(&ChannelUpdatedEvent {
        channel_id: 3,
        is_error: true,
        channel_label: "bad".into(),
        ..Default::default()
    });
    assert_eq!(ch.name(), "renamed");
}

// ---------------------------------------------------------------- cache

fn detail_api(seen_ids: Arc<Mutex<Vec<i64>>>) -> Api {
    Arc::new(move |name, body| match name {
        "ListChannelDetail" => {
            let id = mezon_protocol::api::ListChannelDetailRequest::decode(body)
                .unwrap()
                .channel_id;
            seen_ids.lock().unwrap().push(id);
            if id == 404 {
                ChannelDescription::default().encode_to_vec()
            } else {
                ChannelDescription {
                    channel_id: id,
                    clan_id: 1,
                    r#type: 1,
                    channel_label: format!("c{id}"),
                    ..Default::default()
                }
                .encode_to_vec()
            }
        }
        "ListClanDescs" => ClanDescList {
            clandesc: vec![
                ClanDesc {
                    clan_id: 1,
                    clan_name: "one".into(),
                    ..Default::default()
                },
                ClanDesc {
                    clan_id: 2,
                    clan_name: "two".into(),
                    ..Default::default()
                },
            ],
        }
        .encode_to_vec(),
        "ListChannelDescs" => ChannelDescList {
            channeldesc: vec![
                ChannelDescription {
                    channel_id: 500,
                    r#type: 3,
                    user_ids: vec![42],
                    usernames: vec!["alice".into()],
                    ..Default::default()
                },
                ChannelDescription {
                    channel_id: 501,
                    r#type: 3,
                    user_ids: vec![43],
                    ..Default::default()
                },
            ],
        }
        .encode_to_vec(),
        "CreateChannelDesc" => ChannelDescription {
            channel_id: 900,
            r#type: 3,
            user_ids: vec![77],
            ..Default::default()
        }
        .encode_to_vec(),
        other => panic!("{other}"),
    })
}

#[tokio::test]
async fn concurrent_channel_misses_trigger_exactly_one_rpc() {
    let ids = Arc::new(Mutex::new(vec![]));
    let (_gw, c, _) = setup(detail_api(ids.clone())).await;
    let cache = Cache::new(c.clone());
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let cache = cache.clone();
        set.spawn(async move { cache.get_channel(ChannelId(7)).await });
    }
    while let Some(r) = set.join_next().await {
        assert_eq!(r.unwrap().unwrap().unwrap().name(), "c7");
    }
    assert_eq!(*ids.lock().unwrap(), [7]);
    assert!(cache.get_channel(ChannelId(7)).await.unwrap().is_some());
    assert_eq!(ids.lock().unwrap().len(), 1, "hit");
    assert!(cache.get_channel(ChannelId(404)).await.unwrap().is_none());
    assert!(cache.get_channel(ChannelId(404)).await.unwrap().is_none());
    assert_eq!(ids.lock().unwrap().len(), 3, "misses are not cached");
    c.shutdown().await;
}

#[tokio::test]
async fn get_clan_seeds_every_listed_clan() {
    let (_gw, c, seen) = setup(detail_api(Arc::default())).await;
    let cache = Cache::new(c.clone());
    assert_eq!(
        cache.get_clan(ClanId(1)).await.unwrap().unwrap().name(),
        "one"
    );
    assert_eq!(
        cache.get_clan(ClanId(2)).await.unwrap().unwrap().name(),
        "two"
    );
    assert_eq!(api_names(&seen), ["ListClanDescs"]);
    assert!(cache.get_clan(ClanId(99)).await.unwrap().is_none());
    assert_eq!(api_names(&seen).len(), 2);
    c.shutdown().await;
}

#[tokio::test]
async fn get_user_seeds_dm_peers_and_never_creates_a_dm() {
    let (_gw, c, seen) = setup(detail_api(Arc::default())).await;
    let cache = Cache::new(c.clone());
    let alice = cache.get_user(UserId(42)).await.unwrap().unwrap();
    assert_eq!(
        (alice.dm_channel_id, alice.username.as_str()),
        (Some(ChannelId(500)), "alice")
    );
    assert_eq!(
        cache.user(UserId(43)).unwrap().dm_channel_id,
        Some(ChannelId(501))
    );
    assert_eq!(
        cache.channel(ChannelId(501)).unwrap().dm_peer(),
        Some(UserId(43))
    );
    assert!(cache.get_user(UserId(77)).await.unwrap().is_none());
    assert_eq!(api_names(&seen), ["ListChannelDescs", "ListChannelDescs"]);
    // an explicit DM request creates one
    let u = cache.dm_user(UserId(77)).await.unwrap();
    assert_eq!(u.dm_channel_id, Some(ChannelId(900)));
    assert_eq!(
        cache.user(UserId(77)).unwrap().dm_channel_id,
        Some(ChannelId(900))
    );
    assert_eq!(api_names(&seen).last().unwrap(), "CreateChannelDesc");
    c.shutdown().await;
}

#[tokio::test]
async fn ttl_and_capacity_are_honoured() {
    let ids = Arc::new(Mutex::new(vec![]));
    let (_gw, c, _) = setup(detail_api(ids.clone())).await;
    let cache = Cache::with_config(
        c.clone(),
        CacheConfig::default().ttl(Duration::from_millis(50)),
    );
    cache.get_channel(ChannelId(1)).await.unwrap();
    cache.get_channel(ChannelId(1)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    cache.get_channel(ChannelId(1)).await.unwrap();
    assert_eq!(*ids.lock().unwrap(), [1, 1]);

    let small = Cache::with_config(c.clone(), CacheConfig::default().capacity(1));
    small.insert_channel(Channel::from_desc(ChannelDescription {
        channel_id: 1,
        ..Default::default()
    }));
    small.insert_channel(Channel::from_desc(ChannelDescription {
        channel_id: 2,
        ..Default::default()
    }));
    assert!(small.channel(ChannelId(1)).is_none());
    assert!(small.channel(ChannelId(2)).is_some());
    c.shutdown().await;
}

#[tokio::test]
async fn apply_event_keeps_the_cache_in_sync() {
    let gw = Gateway::start().await;
    let c = gw.client(); // client id 1234 is "self" while there is no session
    let cache = Cache::new(c);
    cache.insert_clan(Clan::from_desc(ClanDesc {
        clan_id: 1,
        clan_name: "c".into(),
        ..Default::default()
    }));

    cache.apply_event(&Event::ChannelCreatedEvent(Arc::new(ChannelCreatedEvent {
        clan_id: 1,
        channel_id: 10,
        channel_label: "new".into(),
        channel_type: 1,
        ..Default::default()
    })));
    assert_eq!(cache.channel(ChannelId(10)).unwrap().name(), "new");
    cache.apply_event(&Event::ChannelUpdatedEvent(Arc::new(ChannelUpdatedEvent {
        clan_id: 1,
        channel_id: 10,
        channel_label: "renamed".into(),
        channel_type: 1,
        ..Default::default()
    })));
    assert_eq!(cache.channel(ChannelId(10)).unwrap().name(), "renamed");
    cache.apply_event(&Event::ChannelDeletedEvent(Arc::new(ChannelDeletedEvent {
        channel_id: 10,
        ..Default::default()
    })));
    assert!(cache.channel(ChannelId(10)).is_none());

    cache.apply_event(&Event::UserChannelAddedEvent(Arc::new(UserChannelAdded {
        channel_desc: Some(ChannelDescription {
            channel_id: 11,
            r#type: 3,
            user_ids: vec![5],
            ..Default::default()
        }),
        users: vec![UserProfileRedis {
            user_id: 5,
            username: "five".into(),
            ..Default::default()
        }],
        ..Default::default()
    })));
    assert_eq!(
        cache.channel(ChannelId(11)).unwrap().kind(),
        ChannelKind::Dm
    );
    let five = cache.user(UserId(5)).unwrap();
    assert_eq!(
        (five.username.as_str(), five.dm_channel_id),
        ("five", Some(ChannelId(11)))
    );

    // someone else removed: kept; the bot removed: dropped
    cache.apply_event(&Event::UserChannelRemovedEvent(Arc::new(
        UserChannelRemoved {
            channel_id: 11,
            user_ids: vec![5],
            ..Default::default()
        },
    )));
    assert!(cache.channel(ChannelId(11)).is_some());
    cache.apply_event(&Event::UserChannelRemovedEvent(Arc::new(
        UserChannelRemoved {
            channel_id: 11,
            user_ids: vec![1234],
            ..Default::default()
        },
    )));
    assert!(cache.channel(ChannelId(11)).is_none());

    cache.apply_event(&Event::UserProfileUpdatedEvent(Arc::new(
        UserProfileUpdatedEvent {
            user_id: 5,
            display_name: "Five".into(),
            ..Default::default()
        },
    )));
    assert_eq!(cache.user(UserId(5)).unwrap().name(), "Five");
    cache.apply_event(&Event::ClanUpdatedEvent(Arc::new(ClanUpdatedEvent {
        clan_id: 1,
        clan_name: "clan".into(),
        ..Default::default()
    })));
    assert_eq!(cache.clan(ClanId(1)).unwrap().name(), "clan");

    cache.apply_event(&Event::ChannelMessage(Arc::new(ChannelMessage {
        sender_id: 5,
        clan_nick: "nick".into(),
        ..Default::default()
    })));
    let five = cache.user(UserId(5)).unwrap();
    assert_eq!(
        (five.name(), five.dm_channel_id),
        ("nick", Some(ChannelId(11)))
    );

    cache.insert_channel(Channel::from_desc(ChannelDescription {
        clan_id: 1,
        channel_id: 12,
        ..Default::default()
    }));
    cache.insert_channel(Channel::from_desc(ChannelDescription {
        clan_id: 2,
        channel_id: 13,
        ..Default::default()
    }));
    cache.apply_event(&Event::UserClanRemovedEvent(Arc::new(UserClanRemoved {
        clan_id: 1,
        user_ids: vec![1234],
    })));
    assert!(cache.clan(ClanId(1)).is_none());
    assert!(cache.channel(ChannelId(12)).is_none());
    assert!(cache.channel(ChannelId(13)).is_some());

    cache.apply_event(&Event::Lagged { skipped: 3 });
    assert_eq!(cache.len(), (0, 0, 0));
}

#[tokio::test]
async fn event_sync_task_follows_pushed_events_until_closed() {
    let (gw, c, _) = setup(Arc::new(|n, _| panic!("{n}"))).await;
    let cache = Cache::new(c.clone());
    cache.spawn_event_sync().unwrap();
    cache.spawn_event_sync().unwrap(); // idempotent
    gw.ws.push(&Envelope {
        cid: 0,
        message: Some(Msg::ChannelCreatedEvent(ChannelCreatedEvent {
            channel_id: 21,
            channel_type: 1,
            ..Default::default()
        })),
    });
    let wait = |present: bool| {
        let cache = cache.clone();
        async move {
            for _ in 0..200 {
                if cache.channel(ChannelId(21)).is_some() == present {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("cache never reached present={present}");
        }
    };
    wait(true).await;
    gw.ws.push(&Envelope {
        cid: 0,
        message: Some(Msg::ChannelDeletedEvent(ChannelDeletedEvent {
            channel_id: 21,
            ..Default::default()
        })),
    });
    wait(false).await;
    tokio::time::timeout(Duration::from_secs(2), cache.close())
        .await
        .unwrap();
    assert!(matches!(cache.spawn_event_sync(), Err(Error::Closed)));
    c.shutdown().await;
}

#[tokio::test]
async fn channel_send_returns_the_stored_message_like_ts_create_message_from_ack() {
    let gw = Gateway::start().await;
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ChannelMessageSend(m)) => vec![reply(
                e,
                Msg::ChannelMessageAck(ChannelMessageAck {
                    channel_id: m.channel_id,
                    message_id: 501,
                    create_time_seconds: 1_700_000_000,
                    username: "bot".into(),
                    ..Default::default()
                }),
            )],
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let ch = Channel::from_desc(ChannelDescription {
        clan_id: 1,
        channel_id: 2,
        r#type: 1,
        ..Default::default()
    });
    let mut text = mezon_sdk::message::RichText::new("@Al hi");
    text.mention_user(UserId(5), "Al").unwrap();
    let out = OutgoingMessage::from(text)
        .attachment(MessageAttachment {
            url: "f.png".into(),
            ..Default::default()
        })
        .topic(MessageId(77));
    let sent = ch.send(&c, &out).await.unwrap();
    assert_eq!(
        (sent.id(), sent.channel_id(), sent.clan_id()),
        (MessageId(501), ChannelId(2), ClanId(1))
    );
    assert_eq!(sent.create_time_seconds(), 1_700_000_000);
    assert_eq!(sent.raw().username, "bot");
    assert_eq!(sent.sender_id(), c.session().unwrap().user_id);
    assert_eq!((sent.mode(), sent.is_public()), (2, true));
    assert_eq!(sent.topic_id(), Some(MessageId(77)));
    assert_eq!(sent.mentions()[0].user_id, 5);
    assert_eq!(sent.attachments()[0].url, "f.png");
    assert!(sent.has_attachments());
    c.shutdown().await;
}

#[tokio::test]
async fn ephemeral_helpers_and_reply_ephemeral_build_ts_payloads() {
    let gw = Gateway::start().await;
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::EphemeralMessageSend(m)) => vec![reply(
                e,
                Msg::ChannelMessageAck(ChannelMessageAck {
                    channel_id: m.message.as_ref().map_or(0, |m| m.channel_id),
                    message_id: 3,
                    ..Default::default()
                }),
            )],
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let ch = Channel::from_desc(ChannelDescription {
        clan_id: 1,
        channel_id: 2,
        r#type: 1,
        ..Default::default()
    });
    let to = [UserId(7)];
    let sent = ch
        .send_ephemeral(&c, &OutgoingMessage::text("a"), &to)
        .await
        .unwrap();
    assert_ne!(sent.message_id, 0, "the id needed to edit or delete it");
    ch.update_ephemeral(&c, MessageId(3), &OutgoingMessage::text("b"), &to)
        .await
        .unwrap();
    ch.delete_ephemeral(&c, MessageId(3), &to).await.unwrap();
    incoming()
        .reply_ephemeral(&c, OutgoingMessage::text("psst"), &to)
        .await
        .unwrap();
    let mut codes = Vec::new();
    while codes.len() < 4 {
        if let Msg::EphemeralMessageSend(e) = next_op(&gw).await {
            assert_eq!(e.receiver_ids, [7]);
            let m = e.message.unwrap();
            codes.push((m.code, m.id, m.topic_id, m.references.len()));
        }
    }
    // send (12), update (14, id), delete (15, id), reply: ref to message 10 and its topic 33
    // A send (code 12) picks a fresh id, so that the message can be edited or deleted later.
    for c in codes.iter_mut().filter(|c| c.0 == 12) {
        assert_ne!(c.1, 0);
        c.1 = 0;
    }
    assert_eq!(
        codes,
        [(12, 0, 0, 0), (14, 3, 0, 0), (15, 3, 0, 0), (12, 0, 33, 1)]
    );
    c.shutdown().await;
}

#[tokio::test]
async fn channel_leave_and_play_media_guard() {
    let gw = Gateway::start().await;
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ChannelLeave(l)) => vec![reply(e, Msg::ChannelLeave(*l))],
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let ch = Channel::from_desc(ChannelDescription {
        clan_id: 1,
        channel_id: 2,
        r#type: 1,
        ..Default::default()
    });
    ch.leave(&c).await.unwrap();
    let left = loop {
        if let Some(Msg::ChannelLeave(l)) = gw.ws.next_request().await.message {
            break l;
        }
    };
    assert_eq!(
        (left.clan_id, left.channel_id, left.channel_type),
        (1, 2, 1)
    );
    assert!(matches!(
        ch.play_media(&c, "http://x/a.mp3", "bot", "Bot", "song")
            .await,
        Err(Error::InvalidInput(_))
    ));
    c.shutdown().await;
}

#[test]
fn channel_accessors_and_update_from_desc() {
    let mut ch = Channel::from_desc(ChannelDescription {
        channel_id: 4,
        r#type: 10,
        category_id: 9,
        category_name: "Voice".into(),
        meeting_code: "abc".into(),
        ..Default::default()
    });
    assert_eq!(
        (
            ch.category_id(),
            ch.category_name(),
            ch.meeting_code(),
            ch.kind()
        ),
        (Some(9), "Voice", "abc", ChannelKind::Voice)
    );
    ch.update_from_desc(ChannelDescription {
        channel_id: 5,
        channel_label: "other".into(),
        ..Default::default()
    });
    assert_eq!(ch.name(), "");
    ch.update_from_desc(ChannelDescription {
        channel_id: 4,
        channel_label: "renamed".into(),
        r#type: 10,
        ..Default::default()
    });
    assert_eq!((ch.name(), ch.meeting_code()), ("renamed", ""));
}

#[test]
fn message_fill_times_only_fills_unknown_times() {
    let a = Message::new(ChannelMessage {
        message_id: 1,
        update_time_seconds: 50,
        ..Default::default()
    });
    let b = Message::new(ChannelMessage {
        message_id: 1,
        create_time_seconds: 10,
        update_time_seconds: 20,
        ..Default::default()
    });
    let f = a.fill_times_from(&b);
    assert_eq!((f.create_time_seconds(), f.update_time_seconds()), (10, 50));
    assert!(f.mentions().is_empty() && f.references().is_empty() && f.reactions().is_empty());
}
