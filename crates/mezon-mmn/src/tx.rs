//! Transaction message, its signing string and the two signature encodings.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Serialize, Serializer};

use crate::address::Address;
use crate::amount::TokenAmount;
use crate::keys::EphemeralKeyPair;
use crate::zk::ZkProof;

/// Kind of MMN transaction. Serialized as its integer code.
///
/// ```
/// assert_eq!(mezon_mmn::TxType::TransferByZk.code(), 0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TxType {
    /// Transfer authorised by a ZK-bound ephemeral key (what `send_token` uses).
    TransferByZk,
    /// Transfer signed directly by the sender's key (faucet/admin).
    TransferByKey,
    /// User content (donation campaign feed).
    UserContent,
}

impl TxType {
    /// Integer code on the wire.
    ///
    /// ```
    /// assert_eq!(mezon_mmn::TxType::TransferByKey.code(), 1);
    /// ```
    #[must_use]
    pub const fn code(self) -> i32 {
        match self {
            Self::TransferByZk => 0,
            Self::TransferByKey => 1,
            Self::UserContent => 2,
        }
    }
}

impl Serialize for TxType {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i32(self.code())
    }
}

/// The `tx_msg` object of `tx.addtx`. All ten fields are always serialized.
///
/// ```
/// use mezon_mmn::{Address, TokenAmount, TxMsg, TxType};
///
/// let from = Address::from_user_id("1840000000000000001")?;
/// let to = Address::from_user_id("1840000000000000002")?;
/// let tx = TxMsg::new(TxType::TransferByZk, &from, &to, TokenAmount::from_whole(5), 7)
///     .with_text_data("Transfer funds");
/// assert!(String::from_utf8(tx.signing_bytes()).unwrap().starts_with("0|26Hyg"));
/// # Ok::<(), mezon_mmn::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct TxMsg {
    /// Transaction kind.
    #[serde(rename = "type")]
    pub tx_type: TxType,
    /// Sender address (base58).
    pub sender: String,
    /// Recipient address (base58).
    pub recipient: String,
    /// Amount in base units, as a decimal string.
    pub amount: String,
    /// Milliseconds since the Unix epoch (not signed).
    pub timestamp: u64,
    /// Free text (the transfer note).
    pub text_data: String,
    /// Sender nonce (pending nonce + 1).
    pub nonce: u64,
    /// JSON text, or empty.
    pub extra_info: String,
    /// Base64 proof from the ZK service (empty for key transfers; not signed).
    pub zk_proof: String,
    /// Base64 public input from the ZK service (empty for key transfers; not signed).
    pub zk_pub: String,
}

impl TxMsg {
    /// A transaction with empty text, extra info and proof, and `timestamp = 0`.
    ///
    /// ```
    /// # use mezon_mmn::{Address, TokenAmount, TxMsg, TxType};
    /// let a = Address::from_bytes(&[1; 32]);
    /// let b = Address::from_bytes(&[2; 32]);
    /// let tx = TxMsg::new(TxType::TransferByKey, &a, &b, TokenAmount::from_whole(1), 1);
    /// assert_eq!(tx.amount, "1000000");
    /// ```
    pub fn new(
        tx_type: TxType,
        sender: &Address,
        recipient: &Address,
        amount: TokenAmount,
        nonce: u64,
    ) -> Self {
        Self {
            tx_type,
            sender: sender.as_str().to_owned(),
            recipient: recipient.as_str().to_owned(),
            amount: amount.to_base_units_string(),
            timestamp: 0,
            text_data: String::new(),
            nonce,
            extra_info: String::new(),
            zk_proof: String::new(),
            zk_pub: String::new(),
        }
    }

    /// Sets `text_data`.
    ///
    /// ```
    /// # use mezon_mmn::{Address, TokenAmount, TxMsg, TxType};
    /// # let a = Address::from_bytes(&[1; 32]);
    /// let tx = TxMsg::new(TxType::TransferByZk, &a, &a, TokenAmount::from_whole(1), 1).with_text_data("hi");
    /// assert_eq!(tx.text_data, "hi");
    /// ```
    #[must_use]
    pub fn with_text_data(mut self, text: impl Into<String>) -> Self {
        self.text_data = text.into();
        self
    }

    /// Sets `extra_info` (JSON text).
    ///
    /// ```
    /// # use mezon_mmn::{Address, TokenAmount, TxMsg, TxType};
    /// # let a = Address::from_bytes(&[1; 32]);
    /// let tx = TxMsg::new(TxType::TransferByZk, &a, &a, TokenAmount::from_whole(1), 1).with_extra_info("{}");
    /// assert_eq!(tx.extra_info, "{}");
    /// ```
    #[must_use]
    pub fn with_extra_info(mut self, json: impl Into<String>) -> Self {
        self.extra_info = json.into();
        self
    }

    /// Sets the timestamp in milliseconds since the Unix epoch.
    ///
    /// ```
    /// # use mezon_mmn::{Address, TokenAmount, TxMsg, TxType};
    /// # let a = Address::from_bytes(&[1; 32]);
    /// let tx = TxMsg::new(TxType::TransferByZk, &a, &a, TokenAmount::from_whole(1), 1).with_timestamp(42);
    /// assert_eq!(tx.timestamp, 42);
    /// ```
    #[must_use]
    pub fn with_timestamp(mut self, millis: u64) -> Self {
        self.timestamp = millis;
        self
    }

    /// Attaches a ZK proof (`zk_proof` and `zk_pub`, copied verbatim).
    ///
    /// ```
    /// # use mezon_mmn::{Address, TokenAmount, TxMsg, TxType, ZkProof};
    /// # let a = Address::from_bytes(&[1; 32]);
    /// let tx = TxMsg::new(TxType::TransferByZk, &a, &a, TokenAmount::from_whole(1), 1)
    ///     .with_zk_proof(&ZkProof::new("cA==", "cQ=="));
    /// assert_eq!(tx.zk_pub, "cQ==");
    /// ```
    #[must_use]
    pub fn with_zk_proof(mut self, proof: &ZkProof) -> Self {
        self.zk_proof.clone_from(&proof.proof);
        self.zk_pub.clone_from(&proof.public_input);
        self
    }

    /// The exact signed bytes:
    /// `{type}|{sender}|{recipient}|{amount}|{text_data}|{nonce}|{extra_info}` (UTF-8, no escaping).
    ///
    /// ```
    /// # use mezon_mmn::{Address, TokenAmount, TxMsg, TxType};
    /// let a = Address::from_bytes(&[0; 32]);
    /// let tx = TxMsg::new(TxType::TransferByZk, &a, &a, TokenAmount::from_whole(1), 3);
    /// let s = format!("0|{a}|{a}|1000000||3|");
    /// assert_eq!(tx.signing_bytes(), s.into_bytes());
    /// ```
    pub fn signing_bytes(&self) -> Vec<u8> {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.tx_type.code(),
            self.sender,
            self.recipient,
            self.amount,
            self.text_data,
            self.nonce,
            self.extra_info
        )
        .into_bytes()
    }

    /// Signs the message and encodes the signature for its type:
    /// `TransferByKey` → `base58(sig)`; others → `base58({"PubKey":b64(pub),"Sig":b64(sig)})`.
    ///
    /// ```
    /// # use mezon_mmn::{Address, EphemeralKeyPair, TokenAmount, TxMsg, TxType};
    /// # let a = Address::from_bytes(&[1; 32]);
    /// # let b = Address::from_bytes(&[2; 32]);
    /// let key = EphemeralKeyPair::generate()?;
    /// let signed = TxMsg::new(TxType::TransferByZk, &a, &b, TokenAmount::from_whole(1), 1).sign(&key);
    /// assert!(!signed.signature().is_empty());
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    #[must_use]
    pub fn sign(self, key: &EphemeralKeyPair) -> SignedTx {
        let sig = key.sign(&self.signing_bytes());
        let signature = match self.tx_type {
            TxType::TransferByKey => bs58::encode(sig).into_string(),
            TxType::TransferByZk | TxType::UserContent => {
                // Base64 output never needs JSON escaping.
                let json = format!(
                    r#"{{"PubKey":"{}","Sig":"{}"}}"#,
                    STANDARD.encode(key.public_key_bytes()),
                    STANDARD.encode(sig)
                );
                bs58::encode(json.as_bytes()).into_string()
            }
        };
        SignedTx {
            tx_msg: self,
            signature,
        }
    }
}

/// A signed transaction: the `params` of `tx.addtx`.
///
/// ```
/// # use mezon_mmn::{Address, EphemeralKeyPair, TokenAmount, TxMsg, TxType};
/// # let a = Address::from_bytes(&[1; 32]);
/// # let b = Address::from_bytes(&[2; 32]);
/// # let key = EphemeralKeyPair::generate()?;
/// let signed = TxMsg::new(TxType::TransferByKey, &a, &b, TokenAmount::from_whole(1), 1).sign(&key);
/// let json = serde_json::to_value(&signed).unwrap();
/// assert_eq!(json["tx_msg"]["type"], 1);
/// # Ok::<(), mezon_mmn::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignedTx {
    tx_msg: TxMsg,
    signature: String,
}

impl SignedTx {
    /// The signed message.
    ///
    /// ```
    /// # use mezon_mmn::{Address, EphemeralKeyPair, TokenAmount, TxMsg, TxType};
    /// # let a = Address::from_bytes(&[1; 32]);
    /// # let key = EphemeralKeyPair::generate()?;
    /// let signed = TxMsg::new(TxType::TransferByKey, &a, &a, TokenAmount::from_whole(1), 9).sign(&key);
    /// assert_eq!(signed.tx_msg().nonce, 9);
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn tx_msg(&self) -> &TxMsg {
        &self.tx_msg
    }

    /// The encoded signature string.
    ///
    /// ```
    /// # use mezon_mmn::{Address, EphemeralKeyPair, TokenAmount, TxMsg, TxType};
    /// # let a = Address::from_bytes(&[1; 32]);
    /// # let key = EphemeralKeyPair::generate()?;
    /// let signed = TxMsg::new(TxType::TransferByKey, &a, &a, TokenAmount::from_whole(1), 9).sign(&key);
    /// assert_eq!(bs58::decode(signed.signature()).into_vec().unwrap().len(), 64);
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn signature(&self) -> &str {
        &self.signature
    }
}
