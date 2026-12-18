//! Token transfers on the MMN ledger (`token` feature), backed by the `mezon-mmn` crate.
//!
//! Besides [`Client::send_token`] the client exposes the building blocks of the TypeScript SDK
//! (`getEphemeralKeyPair`, `getAddress`, `getCurrentNonce`, `getZkProofs`).

use mezon_mmn::{MmnClient, TokenAmount, TokenSender, ZkClient};

use crate::client::Client;
use crate::error::{Error, Result};
use crate::id::UserId;

pub use mezon_mmn::{
    AddTxResponse, Address, EphemeralKeyPair, NonceTag, ProveRequest, SendTokenRequest,
    TokenAmount as Amount, ZkProof,
};

fn map(e: mezon_mmn::Error) -> Error {
    use mezon_mmn::Error as M;
    match e {
        M::InvalidInput(m) | M::InvalidAddress(m) | M::InvalidAmount(m) => {
            Error::InvalidInput(m.to_owned())
        }
        M::SameSenderRecipient => Error::InvalidInput("cannot send tokens to yourself".into()),
        other => Error::Token(other.to_string()),
    }
}

impl Client {
    async fn token_sender(&self) -> Result<&TokenSender> {
        self.token_cell()
            .get_or_try_init(|| async {
                let cfg = self.config();
                let mmn = MmnClient::new(
                    &cfg.mmn_url,
                    cfg.request_timeout.max(mezon_mmn::DEFAULT_TIMEOUT),
                )
                .map_err(map)?;
                let zk = ZkClient::new(&cfg.zk_url, mezon_mmn::DEFAULT_TIMEOUT).map_err(map)?;
                TokenSender::new(mmn, zk, cfg.client_id.get().to_string()).map_err(map)
            })
            .await
    }

    /// Send `amount` tokens to `receiver` from the bot's account.
    ///
    /// The first call generates an ephemeral key and requests a ZK proof for the session's
    /// `id_token`; both are cached and regenerated automatically when the session is renewed with a
    /// different `id_token` (or when the ledger rejects a cached proof, retried once).
    ///
    /// ```no_run
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// use mezon_sdk::UserId;
    /// let tx = client.send_token(UserId(1840000000000000002), 5_u64, Some("thanks")).await?;
    /// println!("{}", tx.tx_hash);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a zero amount or sending to yourself, [`Error::Token`] when the
    /// ledger or proof service rejects the transfer.
    pub async fn send_token(
        &self,
        receiver: UserId,
        amount: impl Into<TokenAmount>,
        note: Option<&str>,
    ) -> Result<AddTxResponse> {
        let mut req = SendTokenRequest::new(receiver.get().to_string(), amount);
        if let Some(n) = note {
            req = req.note(n);
        }
        self.send_token_request(&req).await
    }

    /// Send tokens with every option of the reference SDKs (sender name, extra attribute, custom
    /// `extra_info`); see [`SendTokenRequest`].
    ///
    /// ```no_run
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let req = mezon_sdk::SendTokenRequest::new("1840000000000000002", 5_u64)
    ///     .sender_name("my-bot")
    ///     .note("prize");
    /// client.send_token_request(&req).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// As [`Client::send_token`].
    pub async fn send_token_request(&self, request: &SendTokenRequest) -> Result<AddTxResponse> {
        let session = self.ensure_valid_session(false).await?;
        let sender = self.token_sender().await?;
        sender
            .send_token(session.id_token(), request)
            .await
            .map_err(map)
    }

    /// A fresh ephemeral Ed25519 key pair (TS `getEphemeralKeyPair`).
    ///
    /// ```
    /// let key = mezon_sdk::Client::ephemeral_key_pair()?;
    /// assert_eq!(key.public_key_bytes().len(), 32);
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    ///
    /// # Errors
    /// [`Error::Token`] when the operating system's random generator fails.
    pub fn ephemeral_key_pair() -> Result<EphemeralKeyPair> {
        EphemeralKeyPair::generate().map_err(map)
    }

    /// The MMN ledger address of a user (TS `getAddress`).
    ///
    /// ```
    /// use mezon_sdk::{Client, UserId};
    /// let addr = Client::mmn_address(UserId(1840000000000000001))?;
    /// assert_eq!(addr.as_str(), "26HygD6JrNGpAjKGLrb5x6nhFdctrgXgDzEk1HZcNCSw");
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] never in practice (a user id always has an address).
    pub fn mmn_address(user: UserId) -> Result<Address> {
        Address::from_user_id(&user.get().to_string()).map_err(map)
    }

    /// The ledger nonce of `user`'s account (TS `getCurrentNonce`; the TS default tag is
    /// [`NonceTag::Pending`], the one to use before sending).
    ///
    /// ```no_run
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// use mezon_sdk::NonceTag;
    /// let next = client.current_nonce(client.config().client_id, NonceTag::Pending).await? + 1;
    /// # let _ = next; Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::Token`] when the ledger cannot be reached or answers with an error.
    pub async fn current_nonce(&self, user: UserId, tag: NonceTag) -> Result<u64> {
        let address = Self::mmn_address(user)?;
        self.token_sender()
            .await?
            .mmn()
            .current_nonce(&address, tag)
            .await
            .map_err(map)
    }

    /// Ask the ZK service for a proof binding an ephemeral key to an address (TS `getZkProofs`).
    /// For the bot itself, build the request from the session's `id_token`:
    ///
    /// ```no_run
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// use mezon_sdk::{Client, ProveRequest};
    /// let session = client.ensure_valid_session(false).await?;
    /// let me = client.config().client_id;
    /// let key = Client::ephemeral_key_pair()?;
    /// let req = ProveRequest::new(
    ///     me.get().to_string(),
    ///     &key,
    ///     session.id_token().clone(),
    ///     &Client::mmn_address(me)?,
    /// );
    /// let proof = client.zk_proof(&req).await?;
    /// # let _ = proof; Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::Token`] when the service rejects the request (for example an expired `id_token`).
    pub async fn zk_proof(&self, request: &ProveRequest) -> Result<ZkProof> {
        self.token_sender()
            .await?
            .zk()
            .prove(request)
            .await
            .map_err(map)
    }
}
