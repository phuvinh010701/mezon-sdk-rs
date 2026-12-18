//! Typed operations against the mock gateway.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{ChannelMessageAck, ChannelMessageUpdate, Envelope};
use mezon_sdk::message::{MessageTarget, OutgoingMessage, StreamMode};
use mezon_sdk::{ChannelId, ClanId, Error, MessageId, UserId};
use prost::Message as _;
use support::{Gateway, raw_frame};

fn target() -> MessageTarget {
    MessageTarget::new(ClanId(1), ChannelId(2), StreamMode::Channel, true)
}

fn reply(e: &Envelope, m: Msg) -> Vec<u8> {
    Envelope {
        cid: e.cid,
        message: Some(m),
    }
    .encode_to_vec()
}

fn server_error(e: &Envelope, code: i32, message: &str) -> Vec<u8> {
    reply(
        e,
        Msg::Error(mezon_protocol::rtapi::Error {
            code,
            message: message.into(),
            ..Default::default()
        }),
    )
}

#[tokio::test]
async fn send_message_joins_and_retries_once_when_the_server_demands_it() {
    let gw = Gateway::start().await;
    let sends = Arc::new(AtomicUsize::new(0));
    let joins = Arc::new(AtomicUsize::new(0));
    let (s2, j2) = (sends.clone(), joins.clone());
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ChannelMessageSend(m)) => {
                assert_eq!(m.content, r#"{"t":"hi"}"#);
                if s2.fetch_add(1, Ordering::SeqCst) == 0 {
                    vec![server_error(
                        e,
                        3,
                        "Must join channel before sending messages",
                    )]
                } else {
                    vec![reply(
                        e,
                        Msg::ChannelMessageAck(ChannelMessageAck {
                            channel_id: m.channel_id,
                            message_id: 99,
                            code: 0,
                            ..Default::default()
                        }),
                    )]
                }
            }
            Some(Msg::ChannelJoin(j)) => {
                j2.fetch_add(1, Ordering::SeqCst);
                assert_eq!(
                    (j.clan_id, j.channel_id, j.channel_type, j.is_public),
                    (1, 2, 1, true)
                );
                vec![reply(e, Msg::ChannelJoin(*j))]
            }
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let ack = c
        .send_message(&target(), &OutgoingMessage::text("hi"))
        .await
        .unwrap();
    assert_eq!(ack.message_id, 99);
    assert_eq!(
        (sends.load(Ordering::SeqCst), joins.load(Ordering::SeqCst)),
        (2, 1)
    );
    c.shutdown().await;
}

#[tokio::test]
async fn a_second_not_joined_error_is_returned_not_retried_forever() {
    let gw = Gateway::start().await;
    let sends = Arc::new(AtomicUsize::new(0));
    let s2 = sends.clone();
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ChannelMessageSend(_)) => {
                s2.fetch_add(1, Ordering::SeqCst);
                vec![server_error(e, 3, "nope")]
            }
            Some(Msg::ChannelJoin(j)) => vec![reply(e, Msg::ChannelJoin(*j))],
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let err = c
        .send_message(&target(), &OutgoingMessage::text("hi"))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Server { code: 3, .. }), "{err:?}");
    assert_eq!(sends.load(Ordering::SeqCst), 2);
    c.shutdown().await;
}

#[tokio::test]
async fn invalid_content_is_rejected_before_touching_the_network() {
    let gw = Gateway::start().await;
    let c = gw.client();
    c.connect().await.unwrap();
    let too_long = OutgoingMessage::text("x".repeat(4001));
    let err = c.send_message(&target(), &too_long).await.unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    c.shutdown().await;
}

#[tokio::test]
async fn update_and_delete_go_through_api_requests() {
    let gw = Gateway::start().await;
    gw.ws
        .set_responder(Arc::new(|e: &Envelope| match &e.message {
            Some(Msg::ApiRequestEvent(r)) => {
                let cid = u16::try_from(e.cid).unwrap();
                match r.api_name.as_str() {
                    "UpdateChannelMessage" => {
                        assert_eq!(r.api_index, 181);
                        let u = ChannelMessageUpdate::decode(&r.body[..]).unwrap();
                        assert_eq!(
                            (u.message_id, u.content.as_str()),
                            (55, r#"{"t":"edited"}"#)
                        );
                        vec![raw_frame(
                            cid,
                            0xFF,
                            &ChannelMessageAck {
                                message_id: 55,
                                channel_id: 2,
                                code: 1,
                                ..Default::default()
                            }
                            .encode_to_vec(),
                        )]
                    }
                    "DeleteChannelMessage" => {
                        assert_eq!(r.api_index, 182);
                        vec![raw_frame(cid, 0xFF, &[])]
                    }
                    other => panic!("unexpected api {other}"),
                }
            }
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let ack = c
        .update_message(
            &target(),
            MessageId(55),
            &OutgoingMessage::text("edited"),
            0,
        )
        .await
        .unwrap();
    assert_eq!((ack.message_id, ack.code), (55, 1));
    c.delete_message(&target(), MessageId(55), None, false)
        .await
        .unwrap();
    c.shutdown().await;
}

#[tokio::test]
async fn reaction_and_fire_and_forget_ops_reach_the_wire() {
    let gw = Gateway::start().await;
    gw.ws
        .set_responder(Arc::new(|e: &Envelope| match &e.message {
            Some(Msg::MessageReactionEvent(r)) => {
                vec![reply(e, Msg::MessageReactionEvent(r.clone()))]
            }
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    c.react(&target(), MessageId(5), 77, "😀", UserId(9), false)
        .await
        .unwrap();
    c.send_typing(&target(), None).await.unwrap();
    c.update_status("busy").await.unwrap();
    c.send_voice_joined(Default::default()).await.unwrap();
    let mut seen = vec![];
    let mut rx = gw.ws.received.lock().await;
    while seen.len() < 4 {
        let e = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        match e.message {
            Some(Msg::Ping(_)) | None => {}
            Some(m) => seen.push(m),
        }
    }
    assert!(
        matches!(&seen[0], Msg::MessageReactionEvent(r) if r.emoji_id == 77 && !r.action && r.message_id == 5)
    );
    assert!(matches!(&seen[1], Msg::MessageTypingEvent(t) if t.channel_id == 2));
    assert!(matches!(&seen[2], Msg::StatusUpdate(s) if s.status.as_deref() == Some("busy")));
    assert!(matches!(&seen[3], Msg::VoiceJoinedEvent(_)));
    drop(rx);
    c.shutdown().await;
}

#[tokio::test]
async fn handlers_survive_a_panic_in_an_earlier_event() {
    use mezon_sdk::Event;
    let gw = Gateway::start().await;
    let c = gw.client();
    let seen = Arc::new(AtomicUsize::new(0));
    let s2 = seen.clone();
    c.on_event(move |ev| {
        let s3 = s2.clone();
        async move {
            match ev {
                Event::Connected { .. } => panic!("boom"),
                Event::Other(_) => {
                    s3.fetch_add(1, Ordering::SeqCst);
                }
                _ => {}
            }
        }
    });
    c.connect().await.unwrap();
    gw.ws.push(&Envelope {
        cid: 0,
        message: Some(Msg::ClanJoin(Default::default())),
    });
    for _ in 0..100 {
        if seen.load(Ordering::SeqCst) == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        seen.load(Ordering::SeqCst),
        1,
        "handler died after the panic"
    );
    c.shutdown().await;
}

#[tokio::test]
async fn agent_sse_events_arrive_on_the_client_event_stream() {
    use mezon_sdk::agent::AgentEvent;
    use mezon_sdk::{Client, Config, Event};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let sse = MockServer::start().await;
    let body = "event: message\ndata: {\"event_id\":\"e1\",\"event_type\":\"room_started\",\"timestamp\":\"t\",\"room\":{\"room_id\":\"r\",\"room_name\":\"daily\"},\"metadata\":{}}\n\n";
    Mock::given(method("GET"))
        .and(path("/api/sse/metadata"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(body.as_bytes().to_vec(), "text/event-stream"),
        )
        .mount(&sse)
        .await;
    let cfg = Config::builder()
        .client_id(UserId(1))
        .api_key(String::from("k"))
        .agent_event_url(sse.uri())
        .build()
        .unwrap();
    let c = Client::new(cfg).unwrap();
    let mut ev = c.events();
    c.connect_ai_agent_sse().unwrap();
    c.connect_ai_agent_sse().unwrap(); // idempotent
    let got = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(Event::Agent(AgentEvent::SessionStarted(e))) = ev.next().await {
                return e;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(got.room.room_name, "daily");
    c.disconnect_ai_agent_sse().await;
    c.shutdown().await;
}

#[tokio::test]
async fn joins_are_replayed_after_a_reconnect() {
    let gw = Gateway::start().await;
    let log = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l2 = log.clone();
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ClanJoin(j)) => {
                l2.lock().unwrap().push(format!("clan{}", j.clan_id));
                vec![reply(e, Msg::ClanJoin(*j))]
            }
            Some(Msg::ChannelJoin(j)) => {
                l2.lock().unwrap().push(format!("chan{}", j.channel_id));
                vec![reply(e, Msg::ChannelJoin(*j))]
            }
            Some(Msg::ChannelLeave(l)) => vec![reply(e, Msg::ChannelLeave(*l))],
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    c.join_clan(ClanId(1)).await.unwrap();
    c.join_channel(
        ClanId(1),
        ChannelId(2),
        mezon_sdk::message::ChannelType::Channel,
        true,
    )
    .await
    .unwrap();
    c.join_channel(
        ClanId(1),
        ChannelId(3),
        mezon_sdk::message::ChannelType::Channel,
        true,
    )
    .await
    .unwrap();
    c.leave_channel(
        ClanId(1),
        ChannelId(3),
        mezon_sdk::message::ChannelType::Channel,
        true,
    )
    .await
    .unwrap();
    log.lock().unwrap().clear();
    gw.ws.drop_connections();
    for _ in 0..150 {
        if log.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(log.lock().unwrap().as_slice(), ["clan1", "chan2"]);
    c.shutdown().await;
}
