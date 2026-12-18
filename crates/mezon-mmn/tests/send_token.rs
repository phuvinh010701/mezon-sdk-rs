#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Component tests for the high-level send flow: nonce(pending)+1, extra info, signature,
//! ZK caching and the invalidate-and-retry-once rule.

use std::time::Duration;

use base64::Engine as _;
use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
use mezon_mmn::{
    Address, Error, ExtraInfo, MmnClient, SecretString, SendTokenRequest, TokenSender, ZkClient,
};
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CLIENT: &str = "1840000000000000001";
const RECEIVER: &str = "1840000000000000002";

fn sender(server: &MockServer) -> TokenSender {
    let t = Duration::from_secs(5);
    TokenSender::new(
        MmnClient::new(&format!("{}/mmn-api/", server.uri()), t).unwrap(),
        ZkClient::new(&format!("{}/zk-api", server.uri()), t).unwrap(),
        CLIENT,
    )
    .unwrap()
}

fn token() -> SecretString {
    SecretString::from(String::from("id-token"))
}

async fn mount_prove(server: &MockServer, expect: u64) {
    Mock::given(method("POST"))
        .and(path("/zk-api/prove"))
        .and(body_partial_json(
            json!({"user_id": CLIENT, "jwt": "id-token", "client_type": "mezon",
            "address": Address::from_user_id(CLIENT).unwrap().as_str()}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"proof": "UFJPT0Y=", "public_input": "UFVC"}
        })))
        .expect(expect)
        .mount(server)
        .await;
}

async fn mount_nonce(server: &MockServer, nonce: u64) {
    Mock::given(method("POST"))
        .and(path("/mmn-api"))
        .and(body_partial_json(json!({
            "method": "account.getcurrentnonce",
            "params": {"address": Address::from_user_id(CLIENT).unwrap().as_str(), "tag": "pending"}
        })))
        .respond_with(move |req: &Request| {
            let id = req.body_json::<Value>().unwrap()["id"].clone();
            ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": id,
                "result": {"address": "", "nonce": nonce, "tag": "pending", "error": ""}
            }))
        })
        .mount(server)
        .await;
}

fn addtx_reply(ok: bool) -> impl Fn(&Request) -> ResponseTemplate {
    move |req: &Request| {
        let id = req.body_json::<Value>().unwrap()["id"].clone();
        let result = if ok {
            json!({"ok": true, "tx_hash": "hash-1", "error": ""})
        } else {
            json!({"ok": false, "tx_hash": "", "error": "{\"message\":\"invalid zk proof\"}"})
        };
        ResponseTemplate::new(200)
            .set_body_json(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

fn addtx_requests(reqs: &[Request]) -> Vec<Value> {
    reqs.iter()
        .filter_map(|r| r.body_json::<Value>().ok())
        .filter(|v| v["method"] == "tx.addtx")
        .collect()
}

/// Verifies the `UserSig` signature inside a `tx.addtx` request; returns the embedded public key.
fn verify(params: &Value) -> Vec<u8> {
    let m = &params["tx_msg"];
    let signing = format!(
        "{}|{}|{}|{}|{}|{}|{}",
        m["type"],
        m["sender"].as_str().unwrap(),
        m["recipient"].as_str().unwrap(),
        m["amount"].as_str().unwrap(),
        m["text_data"].as_str().unwrap(),
        m["nonce"],
        m["extra_info"].as_str().unwrap()
    );
    let user_sig: Value = serde_json::from_slice(
        &bs58::decode(params["signature"].as_str().unwrap())
            .into_vec()
            .unwrap(),
    )
    .unwrap();
    let b64 = base64::engine::general_purpose::STANDARD;
    let pk = b64.decode(user_sig["PubKey"].as_str().unwrap()).unwrap();
    let sig = b64.decode(user_sig["Sig"].as_str().unwrap()).unwrap();
    let vk = VerifyingKey::from_bytes(&pk.clone().try_into().unwrap()).unwrap();
    vk.verify(
        signing.as_bytes(),
        &Signature::from_bytes(&sig.try_into().unwrap()),
    )
    .unwrap();
    pk
}

#[tokio::test]
async fn sends_with_pending_nonce_plus_one_and_signed_extra_info() {
    let server = MockServer::start().await;
    mount_prove(&server, 1).await;
    mount_nonce(&server, 41).await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "tx.addtx"})))
        .respond_with(addtx_reply(true))
        .expect(2)
        .mount(&server)
        .await;

    let s = sender(&server);
    let mut custom = ExtraInfo::new();
    custom.insert("order", "A-1");
    let req = SendTokenRequest::new(RECEIVER, 5_u64)
        .sender_name("bot")
        .extra_info(custom);
    assert_eq!(
        s.send_token(&token(), &req).await.unwrap().tx_hash,
        "hash-1"
    );
    // Second send reuses the cached key + proof (prove expected exactly once).
    s.send_token(&token(), &SendTokenRequest::new(RECEIVER, 1_u64).note("n"))
        .await
        .unwrap();

    let txs = addtx_requests(&server.received_requests().await.unwrap());
    assert_eq!(txs.len(), 2);
    let p = &txs[0]["params"];
    let m = &p["tx_msg"];
    assert_eq!(m["type"], 0);
    assert_eq!(m["nonce"], 42);
    assert_eq!(m["amount"], "5000000");
    assert_eq!(m["text_data"], "Transfer funds");
    assert_eq!(m["sender"], Address::from_user_id(CLIENT).unwrap().as_str());
    assert_eq!(
        m["recipient"],
        Address::from_user_id(RECEIVER).unwrap().as_str()
    );
    assert_eq!(m["zk_proof"], "UFJPT0Y=");
    assert_eq!(m["zk_pub"], "UFVC");
    assert!(m["timestamp"].as_u64().unwrap() > 1_600_000_000_000);
    assert_eq!(
        m["extra_info"],
        format!(
            r#"{{"ExtraAttribute":"","UserSenderUsername":"bot","type":"transfer_token","order":"A-1","UserSenderId":"{CLIENT}","UserReceiverId":"{RECEIVER}"}}"#
        )
    );
    let pk1 = verify(p);
    let pk2 = verify(&txs[1]["params"]);
    assert_eq!(pk1, pk2, "cached ephemeral key is reused");
    assert_eq!(txs[1]["params"]["tx_msg"]["text_data"], "n");
}

#[tokio::test]
async fn rejection_with_cached_proof_regenerates_and_retries_once() {
    let server = MockServer::start().await;
    mount_prove(&server, 2).await;
    mount_nonce(&server, 9).await;
    // 1st send ok; 2nd send's first attempt rejected, retry ok.
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "tx.addtx"})))
        .respond_with(addtx_reply(true))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "tx.addtx"})))
        .respond_with(addtx_reply(false))
        .up_to_n_times(1)
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "tx.addtx"})))
        .respond_with(addtx_reply(true))
        .with_priority(3)
        .mount(&server)
        .await;

    let s = sender(&server);
    s.send_token(&token(), &SendTokenRequest::new(RECEIVER, 1_u64))
        .await
        .unwrap();
    s.send_token(&token(), &SendTokenRequest::new(RECEIVER, 2_u64))
        .await
        .unwrap();

    let txs = addtx_requests(&server.received_requests().await.unwrap());
    assert_eq!(txs.len(), 3);
    let keys: Vec<_> = txs.iter().map(|t| verify(&t["params"])).collect();
    assert_eq!(keys[0], keys[1]);
    assert_ne!(keys[1], keys[2], "retry uses a regenerated ephemeral key");
}

#[tokio::test]
async fn rejection_with_fresh_proof_is_not_retried() {
    let server = MockServer::start().await;
    mount_prove(&server, 1).await;
    mount_nonce(&server, 0).await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "tx.addtx"})))
        .respond_with(addtx_reply(false))
        .expect(1)
        .mount(&server)
        .await;
    let err = sender(&server)
        .send_token(&token(), &SendTokenRequest::new(RECEIVER, 1_u64))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::TxRejected { ref message } if message == "invalid zk proof"));
}

#[tokio::test]
async fn validation_happens_before_any_request() {
    let server = MockServer::start().await;
    let s = sender(&server);
    let same = s
        .send_token(&token(), &SendTokenRequest::new(CLIENT, 1_u64))
        .await;
    assert!(matches!(same, Err(Error::SameSenderRecipient)));
    let zero = s
        .send_token(&token(), &SendTokenRequest::new(RECEIVER, 0_u64))
        .await;
    assert!(matches!(zero, Err(Error::InvalidAmount(_))));
    let empty = s
        .send_token(&token(), &SendTokenRequest::new("", 1_u64))
        .await;
    assert!(matches!(empty, Err(Error::InvalidInput(_))));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn zk_failure_propagates_and_is_not_cached() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/zk-api/prove"))
        .respond_with(ResponseTemplate::new(400).set_body_string("authentication failed"))
        .expect(2)
        .mount(&server)
        .await;
    let s = sender(&server);
    for _ in 0..2 {
        let err = s
            .send_token(&token(), &SendTokenRequest::new(RECEIVER, 1_u64))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Http { status: 400, .. }));
    }
}

#[tokio::test]
async fn a_new_id_token_regenerates_the_key_and_proof() {
    let server = MockServer::start().await;
    mount_prove(&server, 1).await;
    Mock::given(method("POST"))
        .and(path("/zk-api/prove"))
        .and(body_partial_json(json!({"jwt": "renewed-token"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"proof": "UFJPT0Y=", "public_input": "UFVC"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    mount_nonce(&server, 1).await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "tx.addtx"})))
        .respond_with(addtx_reply(true))
        .expect(3)
        .mount(&server)
        .await;

    let s = sender(&server);
    let req = SendTokenRequest::new(RECEIVER, 1_u64);
    s.send_token(&token(), &req).await.unwrap();
    s.send_token(&token(), &req).await.unwrap(); // same token: cached
    let renewed = SecretString::from(String::from("renewed-token"));
    s.send_token(&renewed, &req).await.unwrap(); // session renewed: fresh proof

    let txs = addtx_requests(&server.received_requests().await.unwrap());
    let keys: Vec<Vec<u8>> = txs.iter().map(|t| verify(&t["params"])).collect();
    assert_eq!(keys[0], keys[1], "same key while the token is unchanged");
    assert_ne!(keys[1], keys[2], "a new key after the token changed");
}
