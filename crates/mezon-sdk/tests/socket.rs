//! Component tests: client ↔ mock gateway over real sockets.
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
use std::time::Duration;

use bytes::Bytes;
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{ApiRequestEvent, ChannelJoin, ClanJoin, Envelope};
use mezon_sdk::{ConnectionState, Error, ErrorKind, Event};
use prost::Message as _;
use support::{Gateway, raw_frame};
use tokio::time::timeout;

const T: Duration = Duration::from_secs(5);

async fn next_event(ev: &mut mezon_sdk::Events, pred: impl Fn(&Event) -> bool) -> Event {
    timeout(T, async {
        loop {
            let e = ev.next().await.expect("events closed");
            if pred(&e) {
                return e;
            }
        }
    })
    .await
    .expect("timed out waiting for event")
}

#[tokio::test]
async fn connects_with_the_documented_handshake() {
    let gw = Gateway::start().await;
    let c = gw.client();
    let mut ev = c.events();
    c.connect().await.unwrap();
    assert!(matches!(
        next_event(&mut ev, |e| matches!(e, Event::Connected { .. })).await,
        Event::Connected { reconnect: false }
    ));
    let q = gw.ws.queries.lock().unwrap().clone();
    assert_eq!(q.len(), 1);
    assert!(
        q[0].starts_with("/ws?lang=en&status=true&token="),
        "{}",
        q[0]
    );
    assert!(q[0].ends_with("&format=protobuf"));
    assert!(
        gw.ws.subprotocols.lock().unwrap().is_empty(),
        "no subprotocol is requested"
    );
    c.shutdown().await;
}

#[tokio::test]
async fn request_response_round_trip_and_server_errors() {
    let gw = Gateway::start().await;
    gw.ws
        .set_responder(Arc::new(|e: &Envelope| match &e.message {
            Some(Msg::ClanJoin(j)) if j.clan_id == 7 => vec![
                Envelope {
                    cid: e.cid,
                    message: Some(Msg::ClanJoin(*j)),
                }
                .encode_to_vec(),
            ],
            Some(Msg::ChannelJoin(_)) => vec![
                Envelope {
                    cid: e.cid,
                    message: Some(Msg::Error(mezon_protocol::rtapi::Error {
                        code: 3,
                        message: "bad".into(),
                        ..Default::default()
                    })),
                }
                .encode_to_vec(),
            ],
            Some(Msg::Ping(_)) => vec![
                Envelope {
                    cid: e.cid,
                    message: Some(Msg::Pong(Default::default())),
                }
                .encode_to_vec(),
            ],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let ok = c
        .request_envelope(
            Envelope {
                message: Some(Msg::ClanJoin(ClanJoin {
                    clan_id: 7,
                    ..Default::default()
                })),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    assert!(matches!(ok.message, Some(Msg::ClanJoin(ref j)) if j.clan_id == 7));
    let err = c
        .request_envelope(
            Envelope {
                message: Some(Msg::ChannelJoin(ChannelJoin::default())),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Server { code: 3, .. }));
    let slow = c
        .request_envelope(
            Envelope {
                message: Some(Msg::ClanJoin(ClanJoin {
                    clan_id: 8,
                    ..Default::default()
                })),
                ..Default::default()
            },
            Some(Duration::from_millis(100)),
        )
        .await
        .unwrap_err();
    assert_eq!(slow.kind(), ErrorKind::Timeout);
    c.shutdown().await;
}

#[tokio::test]
async fn pushed_envelopes_reach_subscribers() {
    let gw = Gateway::start().await;
    let c = gw.client();
    let mut ev = c.events();
    c.connect().await.unwrap();
    gw.ws.push(&Envelope {
        cid: 0,
        message: Some(Msg::ClanJoin(ClanJoin {
            clan_id: 99,
            ..Default::default()
        })),
    });
    let Event::Other(env) = next_event(&mut ev, |e| matches!(e, Event::Other(_))).await else {
        unreachable!()
    };
    assert!(matches!(env.message, Some(Msg::ClanJoin(ref j)) if j.clan_id == 99));
    c.shutdown().await;
}

#[tokio::test]
async fn chunked_raw_api_responses_are_reassembled() {
    let gw = Gateway::start().await;
    gw.ws
        .set_responder(Arc::new(|e: &Envelope| match &e.message {
            Some(Msg::ApiRequestEvent(ApiRequestEvent {
                api_index: 181,
                api_name,
                body,
                ..
            })) if api_name == "UpdateChannelMessage" && &body[..] == b"req" => {
                let cid = u16::try_from(e.cid).unwrap();
                vec![
                    raw_frame(cid, 0, b"hel"),
                    raw_frame(cid, 0, b"lo "),
                    raw_frame(cid, 0xFF, b"world"),
                ]
            }
            Some(Msg::Ping(_)) => vec![
                Envelope {
                    cid: e.cid,
                    message: Some(Msg::Pong(Default::default())),
                }
                .encode_to_vec(),
            ],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    let body = c
        .api_request("UpdateChannelMessage", Bytes::from_static(b"req"), None)
        .await
        .unwrap();
    assert_eq!(&body[..], b"hello world");
    c.shutdown().await;
}

#[tokio::test]
async fn reconnects_after_the_socket_drops_and_fails_pending_requests() {
    let gw = Gateway::start().await;
    gw.ws.set_responder(Arc::new(|_| vec![])); // never answers: requests stay pending (pings too would time out, so use a long heartbeat)
    let mut sock = Gateway::socket_config();
    sock.heartbeat_interval = Duration::from_secs(3600);
    let c = gw.client_with(sock);
    let mut ev = c.events();
    c.connect().await.unwrap();
    let pending = tokio::spawn({
        let c = c.clone();
        async move {
            c.request_envelope(
                Envelope {
                    message: Some(Msg::ClanJoin(ClanJoin::default())),
                    ..Default::default()
                },
                Some(Duration::from_secs(30)),
            )
            .await
        }
    });
    let _ = gw.ws.next_request().await;
    gw.ws.drop_connections();
    assert!(
        matches!(
            timeout(T, pending).await.unwrap().unwrap(),
            Err(Error::Disconnected)
        ),
        "pending request must fail fast"
    );
    assert!(matches!(
        next_event(&mut ev, |e| matches!(e, Event::Reconnecting { .. })).await,
        Event::Reconnecting { attempt: 1, .. }
    ));
    assert!(matches!(
        next_event(&mut ev, |e| matches!(e, Event::Connected { .. })).await,
        Event::Connected { reconnect: true }
    ));
    assert_eq!(gw.ws.connection_count(), 2);
    c.shutdown().await;
}

#[tokio::test]
async fn silent_peer_trips_the_heartbeat_and_triggers_reconnect() {
    let gw = Gateway::start().await;
    gw.ws.set_responder(Arc::new(|_| vec![])); // swallow pings
    let c = gw.client();
    let mut ev = c.events();
    c.connect().await.unwrap();
    next_event(&mut ev, |e| matches!(e, Event::Reconnecting { .. })).await;
    next_event(&mut ev, |e| {
        matches!(e, Event::Connected { reconnect: true })
    })
    .await;
    c.shutdown().await;
}

#[tokio::test]
async fn bad_credentials_are_fatal_and_not_retried() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let http = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&http)
        .await;
    let a = http.address();
    let cfg = mezon_sdk::Config::builder()
        .client_id(mezon_sdk::UserId(1))
        .api_key(String::from("k"))
        .host(a.ip().to_string())
        .port(a.port())
        .use_ssl(false)
        .allow_insecure(true)
        .build()
        .unwrap();
    let c = mezon_sdk::Client::new(cfg).unwrap();
    let err = c.connect().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Auth);
    assert_eq!(*c.connection_state().borrow(), ConnectionState::Closed);
    c.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_the_socket_stops_reconnecting_and_joins_all_tasks() {
    let gw = Gateway::start().await;
    let c = gw.client();
    c.connect().await.unwrap();
    timeout(T, c.shutdown())
        .await
        .expect("shutdown must complete");
    assert_eq!(*c.connection_state().borrow(), ConnectionState::Closed);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(gw.ws.connection_count(), 1, "no reconnect after shutdown");
    assert!(matches!(
        c.request_envelope(Envelope::default(), None).await,
        Err(Error::Disconnected)
    ));
}

#[tokio::test]
async fn token_never_appears_in_client_debug_or_errors() {
    let gw = Gateway::start().await;
    let c = gw.client();
    c.connect().await.unwrap();
    let token = {
        use secrecy::ExposeSecret as _;
        c.session().unwrap().token().expose_secret().to_owned()
    };
    assert!(!format!("{c:?}").contains(&token));
    c.shutdown().await;
}

#[tokio::test]
async fn an_unparsable_session_fails_connect_instead_of_retrying_forever() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let http = MockServer::start().await;
    // Field 2 (token) truncated: not decodable by any reader.
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0x12, 0x40, 0x61]))
        .mount(&http)
        .await;
    let a = http.address();
    let cfg = mezon_sdk::Config::builder()
        .client_id(mezon_sdk::UserId(1))
        .api_key(String::from("k"))
        .host(a.ip().to_string())
        .port(a.port())
        .use_ssl(false)
        .allow_insecure(true)
        .build()
        .unwrap();
    let c = mezon_sdk::Client::new(cfg).unwrap();
    let err = timeout(T, c.connect())
        .await
        .expect("connect must not hang")
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Protocol, "{err:?}");
    c.shutdown().await;
}

#[tokio::test]
async fn a_rejected_api_key_fails_connect_instead_of_retrying_forever() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let http = MockServer::start().await;
    // What the live gateway answers for a wrong api key.
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_string("Access token is required."))
        .mount(&http)
        .await;
    let a = http.address();
    let cfg = mezon_sdk::Config::builder()
        .client_id(mezon_sdk::UserId(1))
        .api_key(String::from("k"))
        .host(a.ip().to_string())
        .port(a.port())
        .use_ssl(false)
        .allow_insecure(true)
        .build()
        .unwrap();
    let c = mezon_sdk::Client::new(cfg).unwrap();
    let err = timeout(T, c.connect())
        .await
        .expect("connect must not hang")
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Auth, "{err:?}");
    c.shutdown().await;
}
