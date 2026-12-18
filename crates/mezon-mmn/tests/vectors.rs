#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Byte-exact checks against the deterministic vectors in docs/research/mmn.md section 9.

use base64::Engine as _;
use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
use mezon_mmn::{
    Address, EphemeralKeyPair, ExtraInfo, TokenAmount, TxMsg, TxType, transfer_extra_info,
};
use secrecy::{ExposeSecret as _, SecretBox};

const SEED_HEX: &str = "f6d1c48c25d3705715959eb1a750cafe8ce1a95ef9738a4d634b24f206dad506";
const SENDER_ID: &str = "1840000000000000001";
const RECEIVER_ID: &str = "1840000000000000002";
const EXTRA: &str = r#"{"ExtraAttribute":"","UserSenderUsername":"","type":"transfer_token","UserSenderId":"1840000000000000001","UserReceiverId":"1840000000000000002"}"#;
const SIG_HEX: &str = "aa38a73c8f4ab486372af185e42d67e02b4e0db54a462dbeec095c5a4eb377d85c6a7b4b41b63f2baba336137a97ea5e4a6519a68c0494885fce4afaac256108";
const USER_SIG_JSON: &str = r#"{"PubKey":"EaHcYTAo8yav68O/qsxJMoNCv3yhIH2JnP/rgmOMcHY=","Sig":"qjinPI9KtIY3KvGF5C1n4CtODbVKRi2+7AlcWk6zd9hcantLQbY/K6ujNhN6l+peSmUZpowElIhfzkr6rCVhCA=="}"#;
const TYPE0_SIGNATURE: &str = "2hmtNf4MMkiMiyrBhfDoab5SYyiHcLBekAwSVyCLpmHK6sfXLgY1P1rt1V23kaixdWbfkWh99PY7pPeqiuA4QVooKqnhsy2ebam7zytk9wQfUzg4RrNmaFqaYXBjNwiw68pMQ5H2QZ3bgfedaNBHHer4nXkXWLauLbVPRucyxPCkiayt2vDd7FBCuVmnnBySBQydRDsj5tvu2pEPcjn";
const TYPE1_SIGNATURE: &str =
    "2vFX5uSjyGxgUavpSPmBuWnahYeJHfEubBrh6xfwQ9pMmFVgbQfLnkW6YDWXZm3KKUD8PSGWU5jULisKBoWoqbZ1";

fn key() -> EphemeralKeyPair {
    EphemeralKeyPair::from_private_key_hex(SEED_HEX).unwrap()
}

fn tx(tx_type: TxType) -> TxMsg {
    let sender = Address::from_user_id(SENDER_ID).unwrap();
    let recipient = Address::from_user_id(RECEIVER_ID).unwrap();
    TxMsg::new(tx_type, &sender, &recipient, TokenAmount::from_whole(5), 7)
        .with_text_data("Transfer funds")
        .with_extra_info(EXTRA)
        .with_timestamp(1_700_000_000_000)
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn address_vectors() {
    let cases = [
        (
            "3767478432163172990",
            "DqrAfFo3yDQJhKuUo948RG4XfygHJPEe4UhcXxHF8hS2",
        ),
        (SENDER_ID, "26HygD6JrNGpAjKGLrb5x6nhFdctrgXgDzEk1HZcNCSw"),
        (RECEIVER_ID, "HDooZNoHcV2mzBgpbSeDPFaUy7bSHkZRvgT7rsCgs8yA"),
    ];
    for (id, want) in cases {
        assert_eq!(Address::from_user_id(id).unwrap().as_str(), want);
    }
    for valid in [
        "8BH3ZXoAptWYbAc69221kKDrrPzvc4RaJ248qdbTs6k5",
        "CanBzWYv7Rf21DYZR5oDoon7NJmhLQ32eUvmyDGkeyK7",
    ] {
        assert!(Address::parse(valid).is_ok());
    }
}

#[test]
fn public_key_vectors() {
    assert_eq!(
        key().public_key(),
        "2Bq5iv3hxDf7Z8moNVmLzKKKFBWoV48BZ1M1ppqqRJ5j"
    );
    assert_eq!(
        base64::engine::general_purpose::STANDARD.encode(key().public_key_bytes()),
        "EaHcYTAo8yav68O/qsxJMoNCv3yhIH2JnP/rgmOMcHY="
    );
    let faucet = EphemeralKeyPair::from_private_key_hex(
        "8e92cf392cef0388e9855e3375c608b5eb0a71f074827c3d8368fac7d73c30ee",
    )
    .unwrap();
    assert_eq!(
        faucet.public_key(),
        "tCpERuK8HdBMFVShya49pgfBFVyxbzzgDp7EKKE2Nx6"
    );
}

#[test]
fn private_key_hex_formats() {
    let k = key();
    let hex = k.private_key_hex();
    assert_eq!(
        hex.expose_secret(),
        format!("302e020100300506032b657004220420{SEED_HEX}")
    );
    // Upstream's malformed 0x0b length byte is accepted on import (last 32 bytes win).
    let upstream = format!("302e020100300b06032b657004220420{SEED_HEX}");
    assert_eq!(
        EphemeralKeyPair::from_private_key_hex(&upstream)
            .unwrap()
            .public_key(),
        k.public_key()
    );
    let mut seed = [0_u8; 32];
    seed.copy_from_slice(&unhex(SEED_HEX));
    assert_eq!(
        EphemeralKeyPair::from_seed(&SecretBox::new(Box::new(seed))).public_key(),
        k.public_key()
    );
}

#[test]
fn debug_redacts_secret() {
    let dbg = format!("{:?}", key());
    assert!(!dbg.contains(SEED_HEX));
    assert!(dbg.contains("REDACTED"));
}

#[test]
fn extra_info_vector() {
    let info = transfer_extra_info(SENDER_ID, RECEIVER_ID, None, None, &ExtraInfo::new());
    assert_eq!(info.to_json_string(), EXTRA);
}

#[test]
fn type0_signature_vector() {
    let t = tx(TxType::TransferByZk);
    let want = format!(
        "0|26HygD6JrNGpAjKGLrb5x6nhFdctrgXgDzEk1HZcNCSw|HDooZNoHcV2mzBgpbSeDPFaUy7bSHkZRvgT7rsCgs8yA|5000000|Transfer funds|7|{EXTRA}"
    );
    assert_eq!(t.signing_bytes(), want.as_bytes());
    assert_eq!(key().sign(&t.signing_bytes()).to_vec(), unhex(SIG_HEX));

    let signed = t.sign(&key());
    assert_eq!(signed.signature(), TYPE0_SIGNATURE);
    let decoded = bs58::decode(signed.signature()).into_vec().unwrap();
    assert_eq!(String::from_utf8(decoded).unwrap(), USER_SIG_JSON);
}

#[test]
fn type1_signature_vector() {
    let signed = tx(TxType::TransferByKey).sign(&key());
    assert!(signed.tx_msg().signing_bytes().starts_with(b"1|"));
    assert_eq!(signed.signature(), TYPE1_SIGNATURE);
    let raw: [u8; 64] = bs58::decode(TYPE1_SIGNATURE)
        .into_vec()
        .unwrap()
        .try_into()
        .unwrap();
    let vk = VerifyingKey::from_bytes(&key().public_key_bytes()).unwrap();
    vk.verify(
        &signed.tx_msg().signing_bytes(),
        &Signature::from_bytes(&raw),
    )
    .unwrap();
}

#[test]
fn tx_json_shape() {
    let signed = tx(TxType::TransferByZk).sign(&key());
    let v = serde_json::to_value(&signed).unwrap();
    let m = v["tx_msg"].as_object().unwrap();
    assert_eq!(m.len(), 10);
    assert_eq!(v["tx_msg"]["type"], 0);
    assert_eq!(v["tx_msg"]["amount"], "5000000");
    assert_eq!(v["tx_msg"]["nonce"], 7);
    assert_eq!(v["tx_msg"]["timestamp"], 1_700_000_000_000_u64);
    assert_eq!(v["tx_msg"]["zk_proof"], "");
    assert_eq!(v["signature"], TYPE0_SIGNATURE);
}
