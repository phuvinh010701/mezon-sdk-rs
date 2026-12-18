//! MMN token-transfer client for Mezon. **Pre-alpha: the API is not stable yet.**
//!
//! Mezon tokens live on the MMN ledger. Sending tokens is a three-step flow
//! (wire format: `docs/research/mmn.md` in the repository):
//!
//! 1. generate an ephemeral Ed25519 key ([`EphemeralKeyPair`]) and ask the ZK service for a proof
//!    that binds it to the user's address ([`ZkClient`]);
//! 2. read the sender's pending nonce over JSON-RPC ([`MmnClient`]);
//! 3. build, sign and submit a [`TxMsg`].
//!
//! [`TokenSender`] does all of it, caching the key and proof between calls.
//!
//! ```no_run
//! use std::time::Duration;
//! use mezon_mmn::{MmnClient, SecretString, SendTokenRequest, TokenSender, ZkClient};
//!
//! # async fn demo() -> mezon_mmn::Result<()> {
//! let timeout = Duration::from_secs(30);
//! let mmn = MmnClient::new(mezon_mmn::DEFAULT_MMN_URL, timeout)?;
//! let zk = ZkClient::new(mezon_mmn::DEFAULT_ZK_URL, timeout)?;
//! let sender = TokenSender::new(mmn, zk, "1840000000000000001")?;
//!
//! // The Mezon session's `id_token` (not the auth token).
//! let id_token = SecretString::from(String::from("eyJ..."));
//! let receipt = sender
//!     .send_token(&id_token, &SendTokenRequest::new("1840000000000000002", 5_u64).note("thanks"))
//!     .await?;
//! assert!(!receipt.tx_hash.is_empty());
//! # Ok(()) }
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod address;
mod amount;
mod error;
mod extra_info;
mod hex;
mod keys;
mod rpc;
mod send;
mod transport;
mod tx;
mod zk;

pub use address::Address;
pub use amount::{DECIMALS, TokenAmount};
pub use error::{Error, Result, Service};
pub use extra_info::{ExtraInfo, TRANSFER_TOKEN, transfer_extra_info};
pub use keys::EphemeralKeyPair;
pub use rpc::{Account, AddTxResponse, MmnClient, NonceTag};
pub use secrecy::SecretString;
pub use send::{DEFAULT_TEXT_DATA, SendTokenRequest, TokenSender};
pub use tx::{SignedTx, TxMsg, TxType};
pub use zk::{ClientType, ProveRequest, ZkClient, ZkProof};

/// Default MMN JSON-RPC endpoint used by the official SDKs.
///
/// ```
/// assert!(mezon_mmn::DEFAULT_MMN_URL.starts_with("https://"));
/// ```
pub const DEFAULT_MMN_URL: &str = "https://dong.mezon.ai/mmn-api/";

/// Default ZK proof service endpoint used by the official SDKs.
///
/// ```
/// assert!(mezon_mmn::DEFAULT_ZK_URL.ends_with("/zk-api/"));
/// ```
pub const DEFAULT_ZK_URL: &str = "https://dong.mezon.ai/zk-api/";

/// Default request timeout of the MMN libraries (30 s).
///
/// ```
/// assert_eq!(mezon_mmn::DEFAULT_TIMEOUT.as_secs(), 30);
/// ```
pub const DEFAULT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Crate version, sent in the `User-Agent` header.
///
/// ```
/// assert!(!mezon_mmn::VERSION.is_empty());
/// ```
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
