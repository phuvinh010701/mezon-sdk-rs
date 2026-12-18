#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Component tests: JSON-RPC and ZK wire format against wiremock.

use std::time::Duration;

use mezon_mmn::{
    Address, EphemeralKeyPair, Error, MmnClient, NonceTag, ProveRequest, SecretString, Service,
    TokenAmount, TxMsg, TxType, ZkClient,
};
use serde_json::json;
use wiremock::matchers::{body_json, body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const T: Duration = Duration::from_secs(5);

fn addr() -> Address {
    Address::from_user_id("1840000000000000001").unwrap()
}

#[tokio::test]
async fn nonce_request_shape_and_trailing_slash() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mmn-api"))
        .and(header("content-type", "application/json"))
        .and(header("accept", "application/json"))
        .and(body_json(json!({
            "jsonrpc": "2.0",
            "method": "account.getcurrentnonce",
            "params": {"address": addr().as_str(), "tag": "pending"},
            "id": 1
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"address": addr().as_str(), "nonce": 94_548_902, "tag": "pending", "error": ""}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let mmn = MmnClient::new(&format!("{}/mmn-api/", server.uri()), T).unwrap();
    assert_eq!(
        mmn.current_nonce(&addr(), NonceTag::Pending).await.unwrap(),
        94_548_902
    );
}

#[tokio::test]
async fn nonce_error_field_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"address": "", "nonce": 0, "tag": "latest", "error": "account not found"}
        })))
        .mount(&server)
        .await;
    let mmn = MmnClient::new(&server.uri(), T).unwrap();
    let err = mmn
        .current_nonce(&addr(), NonceTag::Latest)
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::Nonce(ref m) if m == "account not found"),
        "{err:?}"
    );
}

#[tokio::test]
async fn account_and_ids_increment() {
    let server = MockServer::start().await;
    for id in [1, 2] {
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"method": "account.getaccount", "id": id})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": id,
                "result": {"address": addr().as_str(), "balance": "123000000", "nonce": 4, "decimals": 6}
            })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let mmn = MmnClient::new(&server.uri(), T).unwrap();
    let a = mmn.account(&addr()).await.unwrap();
    assert_eq!(
        (a.balance.as_str(), a.nonce, a.decimals),
        ("123000000", 4, 6)
    );
    mmn.account(&addr()).await.unwrap();
}

#[tokio::test]
async fn json_rpc_error_object() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "error": {"code": -32601, "message": "method not found", "data": "nope"}
        })))
        .mount(&server)
        .await;
    let mmn = MmnClient::new(&server.uri(), T).unwrap();
    match mmn.account(&addr()).await.unwrap_err() {
        Error::JsonRpc {
            code,
            message,
            data,
        } => {
            assert_eq!(code, -32601);
            assert_eq!(message, "method not found");
            assert_eq!(data, Some(json!("nope")));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn http_error_and_garbage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/bad"))
        .respond_with(ResponseTemplate::new(503).set_body_string("down"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/garbage"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    let bad = MmnClient::new(&format!("{}/bad", server.uri()), T).unwrap();
    let err = bad.account(&addr()).await.unwrap_err();
    assert!(
        matches!(err, Error::Http { service: Service::Mmn, status: 503, ref body_snippet } if body_snippet == "down")
    );
    assert!(err.is_retryable());
    let garbage = MmnClient::new(&format!("{}/garbage", server.uri()), T).unwrap();
    assert!(matches!(
        garbage.account(&addr()).await.unwrap_err(),
        Error::Protocol(_)
    ));
}

#[tokio::test]
async fn request_timeout() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(3)))
        .mount(&server)
        .await;
    let mmn = MmnClient::new(&server.uri(), Duration::from_millis(200)).unwrap();
    let err = mmn.account(&addr()).await.unwrap_err();
    assert!(
        matches!(err, Error::Timeout(d) if d == Duration::from_millis(200)),
        "{err:?}"
    );
}

#[tokio::test]
async fn add_tx_ok_and_rejected() {
    let server = MockServer::start().await;
    let key = EphemeralKeyPair::generate().unwrap();
    let to = Address::from_user_id("1840000000000000002").unwrap();
    let signed = TxMsg::new(
        TxType::TransferByZk,
        &addr(),
        &to,
        TokenAmount::from_whole(1),
        3,
    )
    .sign(&key);
    Mock::given(method("POST"))
        .and(path("/ok"))
        .and(body_partial_json(json!({
            "method": "tx.addtx",
            "params": {"signature": signed.signature(), "tx_msg": {"nonce": 3, "amount": "1000000", "type": 0}}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1, "result": {"ok": true, "tx_hash": "abc", "error": ""}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/no"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"ok": false, "tx_hash": "", "error": "{\"message\":\"insufficient balance\"}"}
        })))
        .mount(&server)
        .await;
    let ok = MmnClient::new(&format!("{}/ok", server.uri()), T).unwrap();
    assert_eq!(ok.add_tx(&signed).await.unwrap().tx_hash, "abc");
    let no = MmnClient::new(&format!("{}/no", server.uri()), T).unwrap();
    let err = no.add_tx(&signed).await.unwrap_err();
    assert!(matches!(err, Error::TxRejected { ref message } if message == "insufficient balance"));
}

#[tokio::test]
async fn zk_prove_request_shape() {
    let server = MockServer::start().await;
    let key = EphemeralKeyPair::generate().unwrap();
    Mock::given(method("POST"))
        .and(path("/zk-api/prove"))
        .and(body_json(json!({
            "user_id": "1840000000000000001",
            "ephemeral_pk": key.public_key(),
            "jwt": "id-token-value",
            "address": addr().as_str(),
            "client_type": "mezon"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"proof": "cHJvb2Y=", "public_input": "cHVi"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let zk = ZkClient::new(&format!("{}/zk-api/", server.uri()), T).unwrap();
    let req = ProveRequest::new(
        "1840000000000000001",
        &key,
        SecretString::from(String::from("id-token-value")),
        &addr(),
    );
    let p = zk.prove(&req).await.unwrap();
    assert_eq!(
        (p.proof.as_str(), p.public_input.as_str()),
        ("cHJvb2Y=", "cHVi")
    );
}

#[tokio::test]
async fn zk_auth_failure_is_http_error_without_secret() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/prove"))
        .respond_with(ResponseTemplate::new(400).set_body_string("authentication failed"))
        .mount(&server)
        .await;
    let zk = ZkClient::new(&server.uri(), T).unwrap();
    let key = EphemeralKeyPair::generate().unwrap();
    let req = ProveRequest::new(
        "1",
        &key,
        SecretString::from(String::from("top-secret-jwt")),
        &addr(),
    );
    let err = zk.prove(&req).await.unwrap_err();
    assert!(matches!(
        err,
        Error::Http {
            service: Service::Zk,
            status: 400,
            ..
        }
    ));
    let text = format!("{err} {err:?}");
    assert!(!text.contains("top-secret-jwt"));
    assert!(!text.contains(addr().as_str()));
}
