//! The abridged TCP transport against a mock TCP gateway (plain TCP: the TLS layer is exercised live).
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

mod support;

use std::time::Duration;

use mezon_protocol::api;
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{ClanJoin, Envelope};
use mezon_sdk::{Client, Config, SocketConfig, TransportKind, UserId};
use prost::Message as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn frame(env: &Envelope) -> Vec<u8> {
    let mut p = env.encode_to_vec();
    while !p.len().is_multiple_of(4) {
        p.push(0);
    }
    let mut v = vec![u8::try_from(p.len() / 4).unwrap()];
    v.extend(p);
    v
}

#[tokio::test]
async fn handshake_ping_request_and_event_over_abridged_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tcp_port = listener.local_addr().unwrap().port();
    let http = MockServer::start().await;
    let token = support::jwt(4_000_000_000);
    let session = api::Session {
        token: token.clone(),
        tcp_url: format!("tcp://127.0.0.1:{tcp_port}"),
        ..Default::default()
    };
    Mock::given(method("POST"))
        .and(path("/v2/apps/authenticate/token"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(session.encode_to_vec()))
        .mount(&http)
        .await;

    let expected_token = token.clone();
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        // Handshake: 0xEF, len/4, zero-padded token.
        let mut head = [0u8; 2];
        s.read_exact(&mut head).await.unwrap();
        assert_eq!(head[0], 0xEF);
        let mut tok = vec![0u8; usize::from(head[1]) * 4];
        s.read_exact(&mut tok).await.unwrap();
        assert_eq!(
            std::str::from_utf8(&tok).unwrap().trim_end_matches('\0'),
            expected_token
        );
        // The heartbeat ping and our request race: serve frames in whatever order they arrive.
        let mut served_join = false;
        while !served_join {
            let mut lead = [0u8; 1];
            s.read_exact(&mut lead).await.unwrap();
            if lead[0] == 0 {
                let mut cid = [0u8; 2];
                s.read_exact(&mut cid).await.unwrap();
                s.write_all(&[0, cid[0], cid[1]]).await.unwrap(); // pong echoes the cid
                continue;
            }
            let mut body = vec![0u8; usize::from(lead[0]) * 4];
            s.read_exact(&mut body).await.unwrap();
            let req =
                Envelope::decode(&body[..body.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1)])
                    .unwrap();
            assert!(matches!(req.message, Some(Msg::ClanJoin(ref j)) if j.clan_id == 5));
            s.write_all(&frame(&Envelope {
                cid: req.cid,
                message: Some(Msg::ClanJoin(ClanJoin {
                    clan_id: 5,
                    ..Default::default()
                })),
            }))
            .await
            .unwrap();
            served_join = true;
        }
        s.write_all(&frame(&Envelope {
            cid: 0,
            message: Some(Msg::ClanJoin(ClanJoin {
                clan_id: 6,
                ..Default::default()
            })),
        }))
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
    });

    let a = http.address();
    let mut sock = SocketConfig::default();
    sock.transport = TransportKind::Tcp;
    let cfg = Config::builder()
        .client_id(UserId(1))
        .api_key(String::from("k"))
        .host(a.ip().to_string())
        .port(a.port())
        .use_ssl(false)
        .allow_insecure(true)
        .socket(sock)
        .build()
        .unwrap();
    let c = Client::new(cfg).unwrap();
    let mut ev = c.events();
    c.connect().await.unwrap();
    let resp = c
        .request_envelope(
            Envelope {
                message: Some(Msg::ClanJoin(ClanJoin {
                    clan_id: 5,
                    ..Default::default()
                })),
                ..Default::default()
            },
            Some(Duration::from_secs(3)),
        )
        .await
        .unwrap();
    assert!(matches!(resp.message, Some(Msg::ClanJoin(ref j)) if j.clan_id == 5));
    let pushed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(mezon_sdk::Event::Other(e)) = ev.next().await {
                return e;
            }
        }
    })
    .await
    .unwrap();
    assert!(matches!(pushed.message, Some(Msg::ClanJoin(ref j)) if j.clan_id == 6));
    c.shutdown().await;
    server.await.unwrap();
}
