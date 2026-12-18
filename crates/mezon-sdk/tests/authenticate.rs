//! Component tests for authentication against a mock gateway.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

use mezon_protocol::api;
use mezon_sdk::{Client, Config, ErrorKind, UserId};
use prost::Message as _;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn jwt(exp: i64) -> String {
    use base64::Engine as _;
    let enc = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    format!(
        "{}.{}.{}",
        enc(b"{}"),
        enc(format!("{{\"exp\":{exp},\"uid\":77}}").as_bytes()),
        enc(b"s")
    )
}

fn session_bytes(exp: i64) -> Vec<u8> {
    api::Session {
        token: jwt(exp),
        refresh_token: jwt(exp + 100),
        api_url: "https://api.example.com".into(),
        ws_url: "ws.example.com".into(),
        ..Default::default()
    }
    .encode_to_vec()
}

fn client(server: &MockServer) -> Client {
    let addr = server.address();
    let cfg = Config::builder()
        .client_id(UserId(1234))
        .api_key(String::from("sekret-key"))
        .host(addr.ip().to_string())
        .port(addr.port())
        .use_ssl(false)
        .allow_insecure(true)
        .build()
        .unwrap();
    Client::new(cfg).unwrap()
}

#[tokio::test]
async fn authenticates_with_expected_wire_format() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/apps/authenticate/token"))
        .and(header("accept", "application/x-protobuf"))
        .and(header("content-type", "application/proto"))
        // base64("sekret-key:")
        .and(header("authorization", "Basic c2VrcmV0LWtleTo="))
        .and(body_json(
            serde_json::json!({"account": {"appid": "1234", "token": "sekret-key"}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(session_bytes(4_000_000_000)))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server);
    let s = c.authenticate().await.unwrap();
    assert_eq!(s.user_id, UserId(77), "falls back to the uid claim");
    assert_eq!(c.session().unwrap().api_url, "https://api.example.com");
}

#[tokio::test]
async fn rejected_credentials_are_auth_errors_without_leaking_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
        .mount(&server)
        .await;
    let err = client(&server).authenticate().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Auth);
    assert!(!format!("{err} {err:?}").contains("sekret-key"));
}

#[tokio::test]
async fn server_errors_keep_status_and_bounded_body() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503).set_body_string("x".repeat(5000)))
        .mount(&server)
        .await;
    match client(&server).authenticate().await.unwrap_err() {
        mezon_sdk::Error::Http {
            status,
            body_snippet,
        } => {
            assert_eq!(status, 503);
            assert_eq!(body_snippet.len(), 1024);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn garbage_body_is_a_protocol_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0xff, 0xff, 0xff]))
        .mount(&server)
        .await;
    assert_eq!(
        client(&server).authenticate().await.unwrap_err().kind(),
        ErrorKind::Protocol
    );
}

#[tokio::test]
async fn timeout_maps_to_timeout_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(2)))
        .mount(&server)
        .await;
    let addr = server.address();
    let cfg = Config::builder()
        .client_id(UserId(1))
        .api_key(String::from("k"))
        .host(addr.ip().to_string())
        .port(addr.port())
        .use_ssl(false)
        .allow_insecure(true)
        .request_timeout(std::time::Duration::from_millis(100))
        .build()
        .unwrap();
    assert_eq!(
        Client::new(cfg)
            .unwrap()
            .authenticate()
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Timeout
    );
}

#[tokio::test]
async fn concurrent_renewals_share_one_round_trip() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(session_bytes(4_000_000_000))
                .set_delay(std::time::Duration::from_millis(100)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server);
    let (a, b, d) = tokio::join!(
        c.ensure_valid_session(false),
        c.ensure_valid_session(false),
        c.ensure_valid_session(false)
    );
    assert!(a.is_ok() && b.is_ok() && d.is_ok());
}

#[tokio::test]
async fn expired_session_is_renewed_and_force_always_renews() {
    let server = MockServer::start().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(session_bytes(now + 5)))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(session_bytes(4_000_000_000)))
        .expect(2)
        .mount(&server)
        .await;
    let c = client(&server);
    c.authenticate().await.unwrap(); // expires in 5 s < 30 s buffer
    c.ensure_valid_session(false).await.unwrap(); // renews (2nd call)
    c.ensure_valid_session(false).await.unwrap(); // still fresh: no call
    c.ensure_valid_session(true).await.unwrap(); // forced (3rd call)
}
