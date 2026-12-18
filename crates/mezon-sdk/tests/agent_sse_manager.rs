//! Component tests for the AI-agent SSE manager against local HTTP servers.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mezon_sdk::agent::{AgentEvent, AgentSseConfig, AgentSseManager, SseLifecycle, SseState};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "s3cr3t/api key";
const ROOM_STARTED: &str = r#"{"event_id":"e1","event_type":"room_started","timestamp":"2026-12-18T00:00:00Z","room":{"room_id":"r1","room_name":"daily"},"metadata":{}}"#;
const ROOM_ENDED: &str = r#"{"event_id":"e2","event_type":"room_ended","timestamp":"2026-12-18T00:10:00Z","room":{"room_id":"r1","room_name":"daily"}}"#;

fn config(base: &str) -> AgentSseConfig {
    let mut c = AgentSseConfig::new(url::Url::parse(base).unwrap(), "1", TOKEN.to_owned().into());
    c.reconnect_delay = Duration::from_millis(10);
    c.max_reconnect_delay = Duration::from_millis(40);
    c.max_jitter = Duration::ZERO;
    c.idle_timeout = None;
    c
}

fn manager(c: AgentSseConfig) -> (AgentSseManager, broadcast::Receiver<AgentEvent>) {
    let (tx, rx) = broadcast::channel(256);
    (AgentSseManager::new(c, tx).unwrap(), rx)
}

/// Collect events until `stop` matches (inclusive); fails after 5 s.
async fn collect_until(
    rx: &mut broadcast::Receiver<AgentEvent>,
    stop: impl Fn(&AgentEvent) -> bool,
) -> Vec<AgentEvent> {
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = rx.recv().await.unwrap();
            let done = stop(&ev);
            out.push(ev);
            if done {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "timed out; last events: {:?}",
            &out[out.len().saturating_sub(6)..]
        )
    });
    out
}

fn sse_ok(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.as_bytes().to_vec(), "text/event-stream")
}

fn assert_no_token(events: &[AgentEvent]) {
    let text = format!("{events:?}");
    assert!(!text.contains("s3cr3t"), "token leaked: {text}");
}

struct RawServer {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

/// A raw HTTP server that answers every connection with SSE headers, writes `chunks` with a
/// short pause between them, then keeps the connection open.
async fn raw_sse_server(chunks: Vec<Vec<u8>>) -> RawServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let seen = Arc::clone(&seen);
            let chunks = chunks.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = sock.read(&mut buf).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&head).into_owned());
                sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n")
                    .await
                    .unwrap();
                for c in chunks {
                    sock.write_all(&c).await.unwrap();
                    sock.flush().await.unwrap();
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                // Hold the stream open until the client goes away.
                let _ = sock.read(&mut buf).await;
            });
        }
    });
    RawServer { base, requests }
}

#[tokio::test]
async fn streams_agent_events_from_split_chunks() {
    let full = format!(
        ": ok\r\n\r\nevent: connected\r\ndata: {{\"connection_id\":\"c1\"}}\r\n\r\ndata: {ROOM_STARTED}\r\n\r\ndata: {{\"event_type\":\"unknown\"}}\n\ndata: not json\n\ndata: {ROOM_ENDED}\r\r"
    );
    let bytes = full.into_bytes();
    // Split at awkward places: inside CRLF, inside field names, inside JSON.
    let chunks: Vec<Vec<u8>> = bytes.chunks(7).map(<[u8]>::to_vec).collect();
    let server = raw_sse_server(chunks).await;
    let (m, mut rx) = manager(config(&server.base));
    m.connect().unwrap();
    let events = collect_until(&mut rx, |e| matches!(e, AgentEvent::SessionEnded(_))).await;
    assert_eq!(events[0], AgentEvent::Lifecycle(SseLifecycle::Open));
    let rooms: Vec<_> = events.iter().filter_map(AgentEvent::room_event).collect();
    assert_eq!(rooms.len(), 2);
    assert_eq!(rooms[0].event_id, "e1");
    assert_eq!(rooms[1].room.room_name, "daily");
    assert!(m.is_connected());

    let req = server.requests.lock().unwrap()[0].clone();
    assert!(
        req.starts_with("GET /api/sse/metadata?appid=1&token=s3cr3t%2Fapi%20key HTTP/1.1"),
        "{req}"
    );
    let lower = req.to_ascii_lowercase();
    assert!(lower.contains("accept: text/event-stream"));
    assert!(lower.contains("cache-control: no-cache"));
    assert!(!lower.contains("authorization"));
    assert!(!lower.contains("last-event-id"));

    m.stop().await;
    assert_eq!(
        rx.recv().await.unwrap(),
        AgentEvent::Lifecycle(SseLifecycle::Closed)
    );
    assert_eq!(m.state(), SseState::Idle);
    m.shutdown().await;
}

#[tokio::test]
async fn connect_is_idempotent() {
    let server = raw_sse_server(vec![b": ok\n\n".to_vec()]).await;
    let (m, mut rx) = manager(config(&server.base));
    for _ in 0..5 {
        m.connect().unwrap();
    }
    collect_until(&mut rx, |e| *e == AgentEvent::Lifecycle(SseLifecycle::Open)).await;
    m.connect().unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.requests.lock().unwrap().len(), 1);
    m.shutdown().await;
    assert!(matches!(m.connect(), Err(mezon_sdk::Error::Closed)));
}

#[tokio::test]
async fn retries_503_with_backoff_then_recovers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/sse/metadata"))
        .and(query_param("appid", "1"))
        .and(query_param("token", TOKEN))
        .and(header("accept", "text/event-stream"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(3)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/sse/metadata"))
        .respond_with(sse_ok(&format!("data: {ROOM_ENDED}\n\n")))
        .mount(&server)
        .await;
    let (m, mut rx) = manager(config(&server.uri()));
    m.connect().unwrap();
    let events = collect_until(&mut rx, |e| matches!(e, AgentEvent::SessionEnded(_))).await;
    assert_no_token(&events);
    let errors: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Lifecycle(SseLifecycle::Error { message, status }) => {
                Some((message.as_str(), *status))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        errors,
        vec![("status=503 Service Unavailable", Some(503)); 3]
    );
    let delays: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Lifecycle(SseLifecycle::Reconnecting {
                attempt,
                delay,
                max_attempts: 0,
            }) => Some((*attempt, delay.as_millis())),
            _ => None,
        })
        .collect();
    assert_eq!(delays, vec![(1, 10), (2, 20), (3, 40)]);
    let n = events.len();
    assert_eq!(
        events[n - 3..n - 1],
        [
            AgentEvent::Lifecycle(SseLifecycle::Reconnected),
            AgentEvent::Lifecycle(SseLifecycle::Open)
        ]
    );
    m.shutdown().await;
}

#[tokio::test]
async fn stream_end_reconnects_and_uses_the_disconnect_reason() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(sse_ok(
            "event: disconnect\ndata: {\"message\":\"Duplicate connection from same appid\"}\n\n",
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(sse_ok(&format!("data: {ROOM_STARTED}\n\n")))
        .mount(&server)
        .await;
    let (m, mut rx) = manager(config(&server.uri()));
    m.connect().unwrap();
    let events = collect_until(&mut rx, |e| matches!(e, AgentEvent::SessionStarted(_))).await;
    assert!(events.contains(&AgentEvent::Lifecycle(SseLifecycle::Error {
        message: "Duplicate connection from same appid".into(),
        status: None,
    })));
    assert!(events.contains(&AgentEvent::Lifecycle(SseLifecycle::Reconnected)));
    m.shutdown().await;
}

#[tokio::test]
async fn gives_up_after_max_attempts() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401))
        .expect(3)
        .mount(&server)
        .await;
    let mut c = config(&server.uri());
    c.max_attempts = 2;
    let (m, mut rx) = manager(c);
    m.connect().unwrap();
    let events = collect_until(&mut rx, |e| {
        *e == AgentEvent::Lifecycle(SseLifecycle::Closed)
    })
    .await;
    let errors = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                AgentEvent::Lifecycle(SseLifecycle::Error {
                    status: Some(401),
                    ..
                })
            )
        })
        .count();
    assert_eq!(errors, 3);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(m.state(), SseState::Idle);
    m.shutdown().await;
    server.verify().await;
}

#[tokio::test]
async fn stop_while_connecting_is_prompt() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(sse_ok("data: x\n\n").set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let (m, mut rx) = manager(config(&server.uri()));
    m.connect().unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(m.state(), SseState::Connecting);
    tokio::time::timeout(Duration::from_secs(2), m.shutdown())
        .await
        .unwrap();
    assert_eq!(
        rx.recv().await.unwrap(),
        AgentEvent::Lifecycle(SseLifecycle::Closed)
    );
}

#[tokio::test]
async fn idle_timeout_triggers_reconnect() {
    let server = raw_sse_server(vec![b": ok\n\n".to_vec()]).await;
    let mut c = config(&server.base);
    c.idle_timeout = Some(Duration::from_millis(150));
    let (m, mut rx) = manager(c);
    m.connect().unwrap();
    let events = collect_until(&mut rx, |e| {
        *e == AgentEvent::Lifecycle(SseLifecycle::Reconnected)
    })
    .await;
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::Lifecycle(SseLifecycle::Error { message, status: None }) if message.starts_with("no data received")
    )));
    m.shutdown().await;
}

#[tokio::test]
async fn errors_never_contain_the_token() {
    // Wrong content type, then a refused connection: both messages must be token-free.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    let (m, mut rx) = manager(config(&server.uri()));
    m.connect().unwrap();
    let events = collect_until(&mut rx, |e| {
        matches!(e, AgentEvent::Lifecycle(SseLifecycle::Error { .. }))
    })
    .await;
    assert_no_token(&events);
    assert!(!format!("{m:?}").contains("s3cr3t"));
    m.shutdown().await;

    let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", unused.local_addr().unwrap());
    drop(unused);
    let (m, mut rx) = manager(config(&base));
    m.connect().unwrap();
    let events = collect_until(&mut rx, |e| {
        matches!(e, AgentEvent::Lifecycle(SseLifecycle::Error { .. }))
    })
    .await;
    assert_no_token(&events);
    m.shutdown().await;
}

#[test]
fn connect_outside_a_runtime_is_an_error() {
    let (tx, _rx) = broadcast::channel(4);
    let m = AgentSseManager::new(config("http://127.0.0.1:9/"), tx).unwrap();
    assert!(matches!(
        m.connect(),
        Err(mezon_sdk::Error::InvalidInput(_))
    ));
}

#[test]
fn invalid_config_is_rejected() {
    let (tx, _rx) = broadcast::channel(4);
    let mut c = config("http://127.0.0.1:9/");
    c.headers.push(("bad header".into(), "v".into()));
    assert!(matches!(
        AgentSseManager::new(c, tx.clone()),
        Err(mezon_sdk::Error::InvalidInput(_))
    ));
    let c = AgentSseConfig::new(
        url::Url::parse("http://h/").unwrap(),
        "1",
        String::new().into(),
    );
    assert!(matches!(
        AgentSseManager::new(c, tx),
        Err(mezon_sdk::Error::InvalidInput(_))
    ));
}
