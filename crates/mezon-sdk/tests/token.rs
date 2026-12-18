//! `Client::send_token` against mock auth, MMN and ZK servers.
#![cfg(feature = "token")]
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

mod support;

use mezon_protocol::api::Session;
use mezon_sdk::{Client, Config, Error, UserId};
use prost::Message as _;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

#[tokio::test]
async fn send_token_authenticates_proves_and_submits() {
    let server = MockServer::start().await;
    let session = Session {
        token: support::jwt(4_000_000_000),
        id_token: "the-id-token".into(),
        ..Default::default()
    };
    Mock::given(method("POST"))
        .and(path("/v2/apps/authenticate/token"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(session.encode_to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/zk-api/prove"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": {"proof": "UFJPT0Y=", "public_input": "UFVC"}})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/mmn-api"))
        .respond_with(|req: &Request| {
            let v = req.body_json::<Value>().unwrap();
            let result = match v["method"].as_str().unwrap() {
                "account.getcurrentnonce" => {
                    json!({"address": "", "nonce": 41, "tag": "pending", "error": ""})
                }
                "tx.addtx" => {
                    assert_eq!(v["params"]["tx_msg"]["nonce"], 42);
                    json!({"ok": true, "tx_hash": "hash-1", "error": ""})
                }
                other => panic!("unexpected rpc {other}"),
            };
            ResponseTemplate::new(200)
                .set_body_json(json!({"jsonrpc": "2.0", "id": v["id"], "result": result}))
        })
        .mount(&server)
        .await;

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
    let c = Client::new(cfg).unwrap();
    let tx = c
        .send_token(UserId(1840000000000000002), 5_u64, Some("thanks"))
        .await
        .unwrap();
    assert_eq!(tx.tx_hash, "hash-1");
    // The proof is cached: a second transfer must not call /prove again (expect(1) above).
    c.send_token(UserId(1840000000000000002), 1_u64, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn invalid_transfers_fail_before_the_network() {
    let server = MockServer::start().await;
    let session = Session {
        token: support::jwt(4_000_000_000),
        id_token: "t".into(),
        ..Default::default()
    };
    Mock::given(method("POST"))
        .and(path("/v2/apps/authenticate/token"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(session.encode_to_vec()))
        .mount(&server)
        .await;
    let a = server.address();
    let cfg = Config::builder()
        .client_id(UserId(5))
        .api_key(String::from("k"))
        .host(a.ip().to_string())
        .port(a.port())
        .use_ssl(false)
        .allow_insecure(true)
        .build()
        .unwrap();
    let c = Client::new(cfg).unwrap();
    assert!(matches!(
        c.send_token(UserId(6), 0_u64, None).await.unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert!(matches!(
        c.send_token(UserId(5), 1_u64, None).await.unwrap_err(),
        Error::InvalidInput(_)
    ));
}
