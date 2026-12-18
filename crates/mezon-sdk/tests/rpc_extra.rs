//! Component tests for the TS-parity RPCs (polls, stream playback, CDN signature), the connection
//! supervisor's recovery paths (forced re-authentication, healthy-endpoint fallback) and the
//! `token` helpers, all against local mocks.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use mezon_protocol::api::{
    self, ClosePollRequest, CreatePollRequest, CreatePollResponse, GenerateCdnSignatureRequest,
    GenerateCdnSignatureResponse, GetPollRequest, GetPollResponse, GetStreamPlaybackRequest,
    GetStreamPlaybackResponse, PollAnswer, PollVoterDetail,
};
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{Envelope, Pong};
use mezon_sdk::{ChannelId, Client, Config, Error, ErrorKind, Event, MessageId, UserId};
use prost::Message as _;
use support::{Gateway, MockWs, jwt, raw_frame};
use tokio::io::AsyncWriteExt as _;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const AUTH: &str = "/v2/apps/authenticate/token";
const HEALTHY: &str = "/v2/healthy/endpoint";

type Seen = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// A connected client whose gateway answers API calls with `answer(name, body)`.
async fn rpc_client(
    answer: impl Fn(&str, &[u8]) -> Result<Vec<u8>, u16> + Send + Sync + 'static,
) -> (Gateway, Client, Seen) {
    let gw = Gateway::start().await;
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ApiRequestEvent(r)) => {
                s2.lock()
                    .unwrap()
                    .push((r.api_name.clone(), r.body.to_vec()));
                let cid = u16::try_from(e.cid).unwrap();
                match answer(&r.api_name, &r.body) {
                    Ok(body) => vec![raw_frame(cid, 0xFF, &body)],
                    Err(code) => vec![raw_frame(cid, (u32::from(code) << 16) | 0xFF, b"denied")],
                }
            }
            Some(Msg::Ping(_)) => vec![pong(e)],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    (gw, c, seen)
}

fn pong(e: &Envelope) -> Vec<u8> {
    Envelope {
        cid: e.cid,
        message: Some(Msg::Pong(Pong {})),
    }
    .encode_to_vec()
}

#[tokio::test]
async fn poll_rpcs_send_the_documented_requests_and_decode_the_answers() {
    let (_gw, c, seen) = rpc_client(|name, _| match name {
        "CreatePoll" => Ok(CreatePollResponse {
            poll_id: 11,
            message_id: 12,
            question: "Lunch?".into(),
            answers: vec![PollAnswer {
                index: 0,
                label: "Pho".into(),
            }],
            answer_counts: vec![0],
            ..Default::default()
        }
        .encode_to_vec()),
        "GetPoll" => Ok(GetPollResponse {
            poll_id: 11,
            total_votes: 3,
            voter_details: vec![PollVoterDetail {
                answer_index: 0,
                user_ids: vec![5, 6, 7],
            }],
            ..Default::default()
        }
        .encode_to_vec()),
        "ClosePoll" => Ok(vec![]),
        _ => Err(404),
    })
    .await;

    let req = CreatePollRequest {
        clan_id: 1,
        channel_id: 2,
        question: "Lunch?".into(),
        answers: vec!["Pho".into(), "Bun".into()],
        expire_hours: 24,
        r#type: api::PollType::Multiple as i32,
    };
    let created = c.create_poll(&req).await.unwrap();
    assert_eq!((created.poll_id, created.message_id), (11, 12));
    assert_eq!(created.answers[0].label, "Pho");

    let got = c.get_poll(11, MessageId(12), ChannelId(2)).await.unwrap();
    assert_eq!(got.total_votes, 3);
    assert_eq!(got.voter_details[0].user_ids, vec![5, 6, 7]);
    c.close_poll(11, MessageId(12), ChannelId(2)).await.unwrap();

    let calls = seen.lock().unwrap().clone();
    let names: Vec<&str> = calls.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["CreatePoll", "GetPoll", "ClosePoll"]);
    assert_eq!(CreatePollRequest::decode(&calls[0].1[..]).unwrap(), req);
    let ids = GetPollRequest::decode(&calls[1].1[..]).unwrap();
    assert_eq!((ids.poll_id, ids.message_id, ids.channel_id), (11, 12, 2));
    let ids = ClosePollRequest::decode(&calls[2].1[..]).unwrap();
    assert_eq!((ids.poll_id, ids.message_id, ids.channel_id), (11, 12, 2));
}

#[tokio::test]
async fn poll_input_is_validated_before_anything_is_sent() {
    let (_gw, c, seen) = rpc_client(|_, _| Ok(vec![])).await;
    let mut req = CreatePollRequest {
        channel_id: 2,
        question: "q".into(),
        answers: vec!["a".into()],
        ..Default::default()
    };
    req.channel_id = 0;
    assert!(matches!(
        c.create_poll(&req).await,
        Err(Error::InvalidInput(_))
    ));
    req.channel_id = 2;
    req.question = "  ".into();
    assert!(matches!(
        c.create_poll(&req).await,
        Err(Error::InvalidInput(_))
    ));
    req.question = "q".into();
    req.answers.clear();
    assert!(matches!(
        c.create_poll(&req).await,
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        c.get_poll(0, MessageId(1), ChannelId(1)).await,
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        c.close_poll(1, MessageId(1), ChannelId(0)).await,
        Err(Error::InvalidInput(_))
    ));
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stream_playback_and_cdn_signature() {
    let (_gw, c, seen) = rpc_client(|name, _| match name {
        "GetStreamPlayback" => Ok(GetStreamPlaybackResponse {
            token: "t".into(),
            hls_url: "https://hls".into(),
            expires_at: 9,
            ..Default::default()
        }
        .encode_to_vec()),
        "GenerateCDNSignature" => Ok(GenerateCdnSignatureResponse {
            signature: "sig".into(),
        }
        .encode_to_vec()),
        _ => Err(404),
    })
    .await;
    let p = c.stream_playback(ChannelId(5), true).await.unwrap();
    assert_eq!((p.hls_url.as_str(), p.expires_at), ("https://hls", 9));
    assert_eq!(c.cdn_signature(ChannelId(5)).await.unwrap(), "sig");
    assert!(matches!(
        c.cdn_signature(ChannelId(0)).await,
        Err(Error::InvalidInput(_))
    ));

    let calls = seen.lock().unwrap().clone();
    let req = GetStreamPlaybackRequest::decode(&calls[0].1[..]).unwrap();
    assert_eq!((req.channel_id, req.publish), (5, true));
    let req = GenerateCdnSignatureRequest::decode(&calls[1].1[..]).unwrap();
    assert_eq!(req.channel_id, 5);
}

#[tokio::test]
async fn server_errors_surface_with_their_code() {
    let (_gw, c, _seen) = rpc_client(|_, _| Err(403)).await;
    assert!(matches!(
        c.get_poll(1, MessageId(1), ChannelId(1)).await,
        Err(Error::Server { code: 403, .. })
    ));
}

// ---------------------------------------------------------------- supervisor recovery

fn session(ws_url: &str, session_id: &str) -> api::Session {
    api::Session {
        token: jwt(4_000_000_000),
        refresh_token: jwt(4_000_001_000),
        api_url: "http://127.0.0.1:1".into(),
        ws_url: ws_url.into(),
        session_id: session_id.into(),
        ..Default::default()
    }
}

async fn mount_auth(http: &MockServer, s: &api::Session, times: Option<u64>) {
    let mut m = Mock::given(method("POST"))
        .and(path(AUTH))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(s.encode_to_vec()));
    if let Some(n) = times {
        m = m.up_to_n_times(n);
    }
    m.mount(http).await;
}

async fn auth_calls(http: &MockServer) -> usize {
    http.received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == AUTH)
        .count()
}

async fn healthy_calls(http: &MockServer) -> usize {
    http.received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == HEALTHY)
        .count()
}

fn client_for(http: &MockServer) -> Client {
    let a = http.address();
    let cfg = Config::builder()
        .client_id(UserId(1234))
        .api_key(String::from("sekret-key"))
        .host(a.ip().to_string())
        .port(a.port())
        .use_ssl(false)
        .allow_insecure(true)
        .socket(Gateway::socket_config())
        .build()
        .unwrap();
    Client::new(cfg).unwrap()
}

/// A port nothing listens on.
async fn dead_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

/// A WebSocket server that answers the first `reject` handshakes with HTTP 401, then accepts and
/// answers pings. Returns its port and the number of handshakes seen.
async fn flaky_ws(reject: usize) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(AtomicUsize::new(0));
    let s2 = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let n = s2.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                if n < reject {
                    let _ = sock
                        .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    let _ = sock.shutdown().await;
                    return;
                }
                let Ok(ws) = tokio_tungstenite::accept_async(sock).await else {
                    return;
                };
                let (mut sink, mut stream) = ws.split();
                while let Some(Ok(m)) = stream.next().await {
                    if let Message::Binary(b) = m {
                        let env = Envelope::decode(&b[..]).unwrap();
                        if matches!(env.message, Some(Msg::Ping(_)))
                            && sink.send(Message::Binary(pong(&env).into())).await.is_err()
                        {
                            return;
                        }
                    }
                }
            });
        }
    });
    (port, seen)
}

#[tokio::test]
async fn a_rejected_handshake_forces_one_reauthentication_then_connects() {
    let http = MockServer::start().await;
    let (port, handshakes) = flaky_ws(1).await;
    mount_auth(&http, &session(&format!("127.0.0.1:{port}"), ""), None).await;
    let c = client_for(&http);
    tokio::time::timeout(Duration::from_secs(5), c.connect())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(handshakes.load(Ordering::SeqCst), 2);
    assert_eq!(
        auth_calls(&http).await,
        2,
        "initial login + one forced renewal"
    );
    c.shutdown().await;
}

#[tokio::test]
async fn a_persistently_rejected_session_is_fatal_after_one_renewal() {
    let http = MockServer::start().await;
    let (port, handshakes) = flaky_ws(usize::MAX).await;
    mount_auth(&http, &session(&format!("127.0.0.1:{port}"), ""), None).await;
    let c = client_for(&http);
    let err = tokio::time::timeout(Duration::from_secs(5), c.connect())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Auth, "{err}");
    assert_eq!(handshakes.load(Ordering::SeqCst), 2);
    assert_eq!(auth_calls(&http).await, 2);
}

#[tokio::test]
async fn a_connection_dropped_right_away_renews_the_session_once() {
    let gw = Gateway::start().await;
    let c = gw.client();
    let mut events = c.events();
    c.connect().await.unwrap();
    assert_eq!(auth_calls(&gw.http).await, 1);
    gw.ws.drop_connections(); // well within the 200 ms heartbeat period: a "quick close"
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(e) = events.next().await {
            if matches!(e, Event::Connected { reconnect: true }) {
                break;
            }
        }
    })
    .await
    .expect("reconnects");
    assert_eq!(auth_calls(&gw.http).await, 2, "one forced renewal");
    c.shutdown().await;
}

#[tokio::test]
async fn a_failed_connect_follows_the_healthy_endpoint() {
    let http = MockServer::start().await;
    let ws = MockWs::start().await;
    let dead = dead_port().await;
    mount_auth(&http, &session(&format!("127.0.0.1:{dead}"), "sid-1"), None).await;
    Mock::given(method("GET"))
        .and(path(HEALTHY))
        .and(header("authorization", "Bearer sid-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ws_url": format!("127.0.0.1:{}", ws.addr.port()),
            "session_id": "sid-2"
        })))
        .mount(&http)
        .await;
    let c = client_for(&http);
    tokio::time::timeout(Duration::from_secs(5), c.connect())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ws.connection_count(), 1);
    assert_eq!(healthy_calls(&http).await, 1);
    assert_eq!(auth_calls(&http).await, 1);
    c.shutdown().await;
}

#[tokio::test]
async fn healthy_endpoint_401_renews_the_session_and_retries() {
    let http = MockServer::start().await;
    let ws = MockWs::start().await;
    let dead = dead_port().await;
    // First login points at a dead node; the renewed session points at a live one.
    mount_auth(
        &http,
        &session(&format!("127.0.0.1:{dead}"), "old"),
        Some(1),
    )
    .await;
    mount_auth(
        &http,
        &session(&format!("127.0.0.1:{}", ws.addr.port()), "new"),
        None,
    )
    .await;
    Mock::given(method("GET"))
        .and(path(HEALTHY))
        .respond_with(ResponseTemplate::new(401))
        .mount(&http)
        .await;
    let c = client_for(&http);
    tokio::time::timeout(Duration::from_secs(5), c.connect())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(healthy_calls(&http).await, 1);
    assert_eq!(auth_calls(&http).await, 2);
    assert_eq!(ws.connection_count(), 1);
    c.shutdown().await;
}

#[tokio::test]
async fn healthy_endpoint_is_asked_at_most_every_fifteen_seconds() {
    let http = MockServer::start().await;
    let dead = dead_port().await;
    mount_auth(&http, &session(&format!("127.0.0.1:{dead}"), ""), None).await;
    Mock::given(method("GET"))
        .and(path(HEALTHY))
        .respond_with(ResponseTemplate::new(503))
        .mount(&http)
        .await;
    let c = client_for(&http);
    let mut state = c.connection_state();
    let runner = tokio::spawn({
        let c = c.clone();
        async move { c.connect().await }
    });
    // Several failed attempts (20..100 ms backoff) within one second.
    let mut backoffs = 0;
    while backoffs < 5 {
        state.changed().await.unwrap();
        if matches!(*state.borrow(), mezon_sdk::ConnectionState::Backoff { .. }) {
            backoffs += 1;
        }
    }
    assert_eq!(healthy_calls(&http).await, 1);
    c.shutdown().await;
    assert!(runner.await.unwrap().is_err());
}

// ---------------------------------------------------------------- token helpers

#[cfg(feature = "token")]
mod token {
    use mezon_sdk::{Client, NonceTag, ProveRequest, UserId};
    use serde_json::{Value, json};
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::*;

    fn session_with_id_token(id_token: &str) -> api::Session {
        api::Session {
            token: jwt(4_000_000_000),
            id_token: id_token.into(),
            ws_url: "127.0.0.1:1".into(),
            ..Default::default()
        }
    }

    fn token_client(server: &MockServer) -> Client {
        let a = server.address();
        let cfg = Config::builder()
            .client_id(UserId(1840000000000000001))
            .api_key(String::from("k"))
            .host(a.ip().to_string())
            .port(a.port())
            .use_ssl(false)
            .allow_insecure(true)
            .mmn_url(format!("{}/mmn-api/", server.uri()))
            .zk_url(format!("{}/zk-api/", server.uri()))
            .build()
            .unwrap();
        Client::new(cfg).unwrap()
    }

    async fn mount_ledger(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/zk-api/prove"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"proof": "UFJPT0Y=", "public_input": "UFVC"}
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/mmn-api"))
            .respond_with(|req: &Request| {
                let body = req.body_json::<Value>().unwrap();
                let result = match body["method"].as_str().unwrap() {
                    "account.getcurrentnonce" => json!({"nonce": 41, "error": ""}),
                    _ => json!({"ok": true, "tx_hash": "h", "error": ""}),
                };
                ResponseTemplate::new(200)
                    .set_body_json(json!({"jsonrpc": "2.0", "id": body["id"], "result": result}))
            })
            .mount(server)
            .await;
    }

    async fn prove_jwts(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/zk-api/prove")
            .map(|r| {
                r.body_json::<Value>().unwrap()["jwt"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn address_and_key_helpers() {
        let addr = Client::mmn_address(UserId(3767478432163172990)).unwrap();
        assert_eq!(
            addr.as_str(),
            "DqrAfFo3yDQJhKuUo948RG4XfygHJPEe4UhcXxHF8hS2"
        );
        let a = Client::ephemeral_key_pair().unwrap();
        let b = Client::ephemeral_key_pair().unwrap();
        assert_ne!(a.public_key(), b.public_key());
    }

    #[tokio::test]
    async fn current_nonce_queries_the_users_address_with_the_tag() {
        let server = MockServer::start().await;
        let user = UserId(1840000000000000002);
        Mock::given(method("POST"))
            .and(path("/mmn-api"))
            .and(body_partial_json(json!({
                "method": "account.getcurrentnonce",
                "params": {"address": Client::mmn_address(user).unwrap().as_str(), "tag": "latest"}
            })))
            .respond_with(|req: &Request| {
                let id = req.body_json::<Value>().unwrap()["id"].clone();
                ResponseTemplate::new(200).set_body_json(
                    json!({"jsonrpc": "2.0", "id": id, "result": {"nonce": 7, "error": ""}}),
                )
            })
            .expect(1)
            .mount(&server)
            .await;
        let c = token_client(&server);
        assert_eq!(c.current_nonce(user, NonceTag::Latest).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn zk_proof_posts_the_request() {
        let server = MockServer::start().await;
        mount_ledger(&server).await;
        let c = token_client(&server);
        let me = c.config().client_id;
        let key = Client::ephemeral_key_pair().unwrap();
        let req = ProveRequest::new(
            me.get().to_string(),
            &key,
            mezon_sdk::SecretString::from("jwt-1".to_owned()),
            &Client::mmn_address(me).unwrap(),
        );
        let proof = c.zk_proof(&req).await.unwrap();
        assert_eq!(proof.proof, "UFJPT0Y=");
        assert_eq!(prove_jwts(&server).await, ["jwt-1"]);
    }

    #[tokio::test]
    async fn a_renewed_session_gets_a_fresh_proof_for_its_id_token() {
        let server = MockServer::start().await;
        mount_ledger(&server).await;
        Mock::given(method("POST"))
            .and(path(AUTH))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(session_with_id_token("id-1").encode_to_vec()),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(AUTH))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(session_with_id_token("id-2").encode_to_vec()),
            )
            .mount(&server)
            .await;
        let c = token_client(&server);
        c.authenticate().await.unwrap();
        let to = UserId(1840000000000000002);
        c.send_token(to, 1_u64, None).await.unwrap();
        c.send_token(to, 1_u64, None).await.unwrap();
        c.ensure_valid_session(true).await.unwrap();
        c.send_token(to, 1_u64, Some("after renewal"))
            .await
            .unwrap();
        assert_eq!(prove_jwts(&server).await, ["id-1", "id-2"]);
    }
}
