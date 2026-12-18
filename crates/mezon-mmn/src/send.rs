//! High-level `send_token`: nonce(pending)+1, extra info, sign, submit; ZK key/proof cached.

use std::time::{SystemTime, UNIX_EPOCH};

use secrecy::{ExposeSecret as _, SecretString};
use sha2::{Digest as _, Sha256};
use tokio::sync::Mutex;

use crate::address::Address;
use crate::amount::TokenAmount;
use crate::error::{Error, Result};
use crate::extra_info::{ExtraInfo, transfer_extra_info};
use crate::keys::EphemeralKeyPair;
use crate::rpc::{AddTxResponse, MmnClient, NonceTag};
use crate::tx::{TxMsg, TxType};
use crate::zk::{ProveRequest, ZkClient, ZkProof};

/// `text_data` used when the request has no (or an empty) note, as in the TypeScript SDK.
///
/// ```
/// assert_eq!(mezon_mmn::DEFAULT_TEXT_DATA, "Transfer funds");
/// ```
pub const DEFAULT_TEXT_DATA: &str = "Transfer funds";

/// Parameters of [`TokenSender::send_token`].
///
/// ```
/// use mezon_mmn::{ExtraInfo, SendTokenRequest};
///
/// let mut custom = ExtraInfo::new();
/// custom.insert("order", "A-1");
/// let req = SendTokenRequest::new("1840000000000000002", 10_u64)
///     .note("lunch")
///     .sender_name("bot")
///     .extra_info(custom);
/// assert_eq!(req.amount.base_units(), 10_000_000);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SendTokenRequest {
    /// Recipient user id (decimal string).
    pub receiver_id: String,
    /// Amount to send (must be non-zero).
    pub amount: TokenAmount,
    /// Sender user id; defaults to the sender's client id.
    pub sender_id: Option<String>,
    /// Sender display name (`UserSenderUsername`).
    pub sender_name: Option<String>,
    /// Transfer note (`text_data`); defaults to [`DEFAULT_TEXT_DATA`].
    pub note: Option<String>,
    /// `ExtraAttribute` value.
    pub extra_attribute: Option<String>,
    /// Extra `extra_info` entries (may override `type`, never the user ids).
    pub extra_info: ExtraInfo,
}

impl SendTokenRequest {
    /// A request to send `amount` (whole tokens via `u64`, or a [`TokenAmount`]) to `receiver_id`.
    ///
    /// ```
    /// let req = mezon_mmn::SendTokenRequest::new("2", "0.5".parse::<mezon_mmn::TokenAmount>()?);
    /// assert_eq!(req.amount.base_units(), 500_000);
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn new(receiver_id: impl Into<String>, amount: impl Into<TokenAmount>) -> Self {
        Self {
            receiver_id: receiver_id.into(),
            amount: amount.into(),
            sender_id: None,
            sender_name: None,
            note: None,
            extra_attribute: None,
            extra_info: ExtraInfo::new(),
        }
    }

    /// Sets the sender user id.
    ///
    /// ```
    /// let req = mezon_mmn::SendTokenRequest::new("2", 1_u64).sender_id("3");
    /// assert_eq!(req.sender_id.as_deref(), Some("3"));
    /// ```
    #[must_use]
    pub fn sender_id(mut self, id: impl Into<String>) -> Self {
        self.sender_id = Some(id.into());
        self
    }

    /// Sets the sender display name.
    ///
    /// ```
    /// let req = mezon_mmn::SendTokenRequest::new("2", 1_u64).sender_name("bot");
    /// assert_eq!(req.sender_name.as_deref(), Some("bot"));
    /// ```
    #[must_use]
    pub fn sender_name(mut self, name: impl Into<String>) -> Self {
        self.sender_name = Some(name.into());
        self
    }

    /// Sets the note.
    ///
    /// ```
    /// let req = mezon_mmn::SendTokenRequest::new("2", 1_u64).note("hi");
    /// assert_eq!(req.note.as_deref(), Some("hi"));
    /// ```
    #[must_use]
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Sets `ExtraAttribute`.
    ///
    /// ```
    /// let req = mezon_mmn::SendTokenRequest::new("2", 1_u64).extra_attribute("x");
    /// assert_eq!(req.extra_attribute.as_deref(), Some("x"));
    /// ```
    #[must_use]
    pub fn extra_attribute(mut self, value: impl Into<String>) -> Self {
        self.extra_attribute = Some(value.into());
        self
    }

    /// Sets custom `extra_info` entries.
    ///
    /// ```
    /// let req = mezon_mmn::SendTokenRequest::new("2", 1_u64).extra_info(mezon_mmn::ExtraInfo::new());
    /// assert!(req.extra_info.is_empty());
    /// ```
    #[must_use]
    pub fn extra_info(mut self, info: ExtraInfo) -> Self {
        self.extra_info = info;
        self
    }
}

#[derive(Debug)]
struct Credentials {
    key: EphemeralKeyPair,
    proof: ZkProof,
    /// SHA-256 of the `id_token` the proof was made for (the token itself is not kept).
    id_token_digest: [u8; 32],
}

fn digest(id_token: &SecretString) -> [u8; 32] {
    Sha256::digest(id_token.expose_secret().as_bytes()).into()
}

/// Sends tokens on behalf of one Mezon client (bot).
///
/// The ephemeral key and its ZK proof are created lazily on the first send and cached for the
/// `id_token` they were proven with: a send with a different `id_token` (the session was renewed)
/// generates a new key and proof first. Sends are serialised (nonce read + submit is not atomic on the server). If a cached proof
/// leads to `tx.addtx` rejection, the key and proof are regenerated and the send is retried
/// once with a fresh nonce.
///
/// ```no_run
/// use mezon_mmn::{MmnClient, SecretString, SendTokenRequest, TokenSender, ZkClient};
/// # async fn demo() -> mezon_mmn::Result<()> {
/// let sender = TokenSender::new(
///     MmnClient::new(mezon_mmn::DEFAULT_MMN_URL, mezon_mmn::DEFAULT_TIMEOUT)?,
///     ZkClient::new(mezon_mmn::DEFAULT_ZK_URL, mezon_mmn::DEFAULT_TIMEOUT)?,
///     "1840000000000000001",
/// )?;
/// let id_token = SecretString::from(String::from("id-token"));
/// let receipt = sender.send_token(&id_token, &SendTokenRequest::new("2", 1_u64)).await?;
/// # let _ = receipt; Ok(()) }
/// ```
#[derive(Debug)]
pub struct TokenSender {
    mmn: MmnClient,
    zk: ZkClient,
    client_id: String,
    client_address: Address,
    state: Mutex<Option<Credentials>>,
}

impl TokenSender {
    /// Creates a sender for the client (bot) user id `client_id`.
    ///
    /// ```
    /// # use mezon_mmn::{MmnClient, TokenSender, ZkClient};
    /// let sender = TokenSender::new(
    ///     MmnClient::new("https://n.example", mezon_mmn::DEFAULT_TIMEOUT)?,
    ///     ZkClient::new("https://z.example", mezon_mmn::DEFAULT_TIMEOUT)?,
    ///     "42",
    /// )?;
    /// assert_eq!(sender.client_address(), &mezon_mmn::Address::from_user_id("42")?);
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn new(mmn: MmnClient, zk: ZkClient, client_id: impl Into<String>) -> Result<Self> {
        let client_id = client_id.into();
        let client_address = Address::from_user_id(&client_id)?;
        Ok(Self {
            mmn,
            zk,
            client_id,
            client_address,
            state: Mutex::new(None),
        })
    }

    /// The client's MMN address.
    ///
    /// ```
    /// # use mezon_mmn::{MmnClient, TokenSender, ZkClient};
    /// # let sender = TokenSender::new(
    /// #     MmnClient::new("https://n.example", mezon_mmn::DEFAULT_TIMEOUT)?,
    /// #     ZkClient::new("https://z.example", mezon_mmn::DEFAULT_TIMEOUT)?, "42")?;
    /// assert!(!sender.client_address().as_str().is_empty());
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn client_address(&self) -> &Address {
        &self.client_address
    }

    /// The underlying ZK proof client.
    ///
    /// ```
    /// # use mezon_mmn::{MmnClient, TokenSender, ZkClient};
    /// # let sender = TokenSender::new(
    /// #     MmnClient::new("https://n.example", mezon_mmn::DEFAULT_TIMEOUT)?,
    /// #     ZkClient::new("https://z.example", mezon_mmn::DEFAULT_TIMEOUT)?, "42")?;
    /// let _zk: &ZkClient = sender.zk();
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn zk(&self) -> &ZkClient {
        &self.zk
    }

    /// The client (bot) user id this sender signs for.
    ///
    /// ```
    /// # use mezon_mmn::{MmnClient, TokenSender, ZkClient};
    /// # let sender = TokenSender::new(
    /// #     MmnClient::new("https://n.example", mezon_mmn::DEFAULT_TIMEOUT)?,
    /// #     ZkClient::new("https://z.example", mezon_mmn::DEFAULT_TIMEOUT)?, "42")?;
    /// assert_eq!(sender.client_id(), "42");
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// The underlying JSON-RPC client.
    ///
    /// ```
    /// # use mezon_mmn::{MmnClient, TokenSender, ZkClient};
    /// # let sender = TokenSender::new(
    /// #     MmnClient::new("https://n.example", mezon_mmn::DEFAULT_TIMEOUT)?,
    /// #     ZkClient::new("https://z.example", mezon_mmn::DEFAULT_TIMEOUT)?, "42")?;
    /// let _mmn: &MmnClient = sender.mmn();
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn mmn(&self) -> &MmnClient {
        &self.mmn
    }

    /// Drops the cached key and proof. Not needed after an `id_token` refresh (a different token
    /// regenerates them automatically); useful to rotate the ephemeral key.
    ///
    /// ```no_run
    /// # async fn demo(sender: &mezon_mmn::TokenSender) {
    /// sender.invalidate().await;
    /// # }
    /// ```
    pub async fn invalidate(&self) {
        *self.state.lock().await = None;
    }

    /// Sends tokens: `nonce = pending(client address) + 1`, type-0 transfer signed with the
    /// ephemeral key, submitted with `tx.addtx`. `id_token` is the Mezon session's id token.
    ///
    /// ```no_run
    /// # async fn demo(sender: &mezon_mmn::TokenSender, id_token: &mezon_mmn::SecretString) -> mezon_mmn::Result<()> {
    /// let r = sender.send_token(id_token, &mezon_mmn::SendTokenRequest::new("2", 3_u64)).await?;
    /// println!("tx {}", r.tx_hash);
    /// # Ok(()) }
    /// ```
    pub async fn send_token(
        &self,
        id_token: &SecretString,
        req: &SendTokenRequest,
    ) -> Result<AddTxResponse> {
        if req.amount.is_zero() {
            return Err(Error::InvalidAmount("amount must be greater than zero"));
        }
        let sender_id = req.sender_id.as_deref().unwrap_or(&self.client_id);
        let sender = Address::from_user_id(sender_id)?;
        let recipient = Address::from_user_id(&req.receiver_id)?;
        if sender == recipient {
            return Err(Error::SameSenderRecipient);
        }
        let extra = transfer_extra_info(
            sender_id,
            &req.receiver_id,
            req.sender_name.as_deref(),
            req.extra_attribute.as_deref(),
            &req.extra_info,
        )
        .to_json_string();
        let text = req
            .note
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or(DEFAULT_TEXT_DATA);
        let draft = TxMsg::new(TxType::TransferByZk, &sender, &recipient, req.amount, 0)
            .with_text_data(text)
            .with_extra_info(extra);

        let mut state = self.state.lock().await;
        let token_digest = digest(id_token);
        let reused = state
            .as_ref()
            .is_some_and(|c| c.id_token_digest == token_digest);
        if !reused {
            *state = Some(self.fresh_credentials(id_token).await?);
        }
        let first = match state.as_ref() {
            Some(creds) => self.submit(creds, draft.clone()).await,
            None => return Err(Error::Protocol(String::from("credentials missing"))),
        };
        match first {
            Err(Error::TxRejected { .. }) if reused => {
                *state = None;
                let creds = self.fresh_credentials(id_token).await?;
                let result = self.submit(&creds, draft).await;
                *state = Some(creds);
                result
            }
            other => other,
        }
    }

    async fn fresh_credentials(&self, id_token: &SecretString) -> Result<Credentials> {
        let key = EphemeralKeyPair::generate()?;
        let proof = self
            .zk
            .prove(&ProveRequest::new(
                self.client_id.clone(),
                &key,
                id_token.clone(),
                &self.client_address,
            ))
            .await?;
        Ok(Credentials {
            key,
            proof,
            id_token_digest: digest(id_token),
        })
    }

    async fn submit(&self, creds: &Credentials, draft: TxMsg) -> Result<AddTxResponse> {
        let pending = self
            .mmn
            .current_nonce(&self.client_address, NonceTag::Pending)
            .await?;
        let mut tx = draft
            .with_timestamp(now_millis())
            .with_zk_proof(&creds.proof);
        tx.nonce = pending
            .checked_add(1)
            .ok_or_else(|| Error::Protocol(String::from("pending nonce overflow")))?;
        self.mmn.add_tx(&tx.sign(&creds.key)).await
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
