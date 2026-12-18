//! Client for the ZK proof service (`POST {endpoint}/prove`).

use std::time::Duration;

use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};

use crate::address::Address;
use crate::error::{Error, Result, Service};
use crate::keys::EphemeralKeyPair;
use crate::transport::{Transport, normalize_base};

/// Who issued the `jwt` in a [`ProveRequest`].
///
/// ```
/// assert_eq!(mezon_mmn::ClientType::default(), mezon_mmn::ClientType::Mezon);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ClientType {
    /// A Mezon session `id_token` (what the SDKs send).
    #[default]
    Mezon,
    /// An OAuth token.
    Oauth,
}

/// Body of `/prove`. `Debug` redacts the jwt.
///
/// ```
/// use mezon_mmn::{Address, EphemeralKeyPair, ProveRequest, SecretString};
///
/// let key = EphemeralKeyPair::generate()?;
/// let addr = Address::from_user_id("42")?;
/// let req = ProveRequest::new("42", &key, SecretString::from(String::from("jwt-secret")), &addr);
/// assert!(!format!("{req:?}").contains("jwt-secret"));
/// # Ok::<(), mezon_mmn::Error>(())
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProveRequest {
    /// The user's decimal id.
    pub user_id: String,
    /// Base58 ephemeral public key.
    pub ephemeral_pk: String,
    /// The session `id_token`.
    pub jwt: SecretString,
    /// The user's address.
    pub address: String,
    /// Token issuer kind.
    pub client_type: ClientType,
}

impl ProveRequest {
    /// Builds a request for `key` bound to `address`, with [`ClientType::Mezon`].
    ///
    /// ```
    /// # use mezon_mmn::{Address, EphemeralKeyPair, ProveRequest, SecretString};
    /// # let key = EphemeralKeyPair::generate()?;
    /// # let addr = Address::from_user_id("42")?;
    /// let req = ProveRequest::new("42", &key, SecretString::from(String::from("t")), &addr);
    /// assert_eq!(req.ephemeral_pk, key.public_key());
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn new(
        user_id: impl Into<String>,
        key: &EphemeralKeyPair,
        jwt: SecretString,
        address: &Address,
    ) -> Self {
        Self {
            user_id: user_id.into(),
            ephemeral_pk: key.public_key().to_owned(),
            jwt,
            address: address.as_str().to_owned(),
            client_type: ClientType::Mezon,
        }
    }
}

#[derive(Serialize)]
struct ProveBody<'a> {
    user_id: &'a str,
    ephemeral_pk: &'a str,
    jwt: &'a str,
    address: &'a str,
    client_type: ClientType,
}

/// A proof from the ZK service: opaque base64 strings, passed verbatim into the transaction.
///
/// ```
/// let p = mezon_mmn::ZkProof::new("cA==", "cQ==");
/// assert_eq!(p.proof, "cA==");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct ZkProof {
    /// Base64 proof (`zk_proof`).
    pub proof: String,
    /// Base64 public input (`zk_pub`).
    pub public_input: String,
}

impl ZkProof {
    /// Builds a proof value (useful for tests and caching).
    ///
    /// ```
    /// let p = mezon_mmn::ZkProof::new("a", "b");
    /// assert_eq!(p.public_input, "b");
    /// ```
    pub fn new(proof: impl Into<String>, public_input: impl Into<String>) -> Self {
        Self {
            proof: proof.into(),
            public_input: public_input.into(),
        }
    }
}

#[derive(Deserialize)]
struct ProveResponse {
    data: ZkProof,
}

/// ZK proof service client.
///
/// ```no_run
/// use mezon_mmn::{Address, EphemeralKeyPair, ProveRequest, SecretString, ZkClient};
/// # async fn demo() -> mezon_mmn::Result<()> {
/// let zk = ZkClient::new(mezon_mmn::DEFAULT_ZK_URL, mezon_mmn::DEFAULT_TIMEOUT)?;
/// let key = EphemeralKeyPair::generate()?;
/// let addr = Address::from_user_id("42")?;
/// let proof = zk.prove(&ProveRequest::new("42", &key, SecretString::from(String::from("id-token")), &addr)).await?;
/// # let _ = proof; Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct ZkClient {
    transport: Transport,
    url: String,
}

impl ZkClient {
    /// Creates a client for `endpoint` (requests go to `{endpoint}/prove`).
    ///
    /// ```
    /// assert!(mezon_mmn::ZkClient::new("https://x.example/zk-api/", mezon_mmn::DEFAULT_TIMEOUT).is_ok());
    /// ```
    pub fn new(endpoint: &str, timeout: Duration) -> Result<Self> {
        Ok(Self {
            transport: Transport::new(timeout)?,
            url: format!("{}/prove", normalize_base(endpoint)?),
        })
    }

    /// Requests a proof. Non-2xx (e.g. 400 `authentication failed`) => [`Error::Http`] with `service: Zk`.
    ///
    /// ```no_run
    /// # async fn demo(zk: &mezon_mmn::ZkClient, req: &mezon_mmn::ProveRequest) -> mezon_mmn::Result<()> {
    /// let proof = zk.prove(req).await?;
    /// # let _ = proof; Ok(()) }
    /// ```
    pub async fn prove(&self, req: &ProveRequest) -> Result<ZkProof> {
        let body = serde_json::to_vec(&ProveBody {
            user_id: &req.user_id,
            ephemeral_pk: &req.ephemeral_pk,
            jwt: req.jwt.expose_secret(),
            address: &req.address,
            client_type: req.client_type,
        })
        .map_err(|e| Error::Protocol(format!("encoding prove request: {e}")))?;
        let bytes = self
            .transport
            .post_json(Service::Zk, "zk prove", &self.url, body)
            .await?;
        let resp: ProveResponse = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Protocol(format!("decoding prove response: {e}")))?;
        Ok(resp.data)
    }
}
