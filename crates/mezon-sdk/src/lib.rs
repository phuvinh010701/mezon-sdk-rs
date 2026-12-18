//! Async Rust SDK for the Mezon platform. **Pre-alpha: the API is not stable yet.**
//!
//! Design documents live in the repository's `docs/` directory (start with `docs/02-architecture.md`).
//!
//! ```no_run
//! use mezon_sdk::{Client, Config};
//!
//! # async fn demo() -> mezon_sdk::Result<()> {
//! let config = Config::builder()
//!     .client_id(1234_i64)
//!     .api_key(String::from("api-key"))
//!     .build()?;
//! let client = Client::new(config)?;
//! let session = client.authenticate().await?;
//! println!("logged in as {}", session.user_id);
//! # Ok(()) }
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod agent;
pub mod cache;
mod client;
mod config;
mod endpoint;
mod error;
mod event;
#[cfg(feature = "__fuzz")]
#[doc(hidden)]
pub mod fuzz_api;
mod http;
mod id;
mod jwt;
pub mod message;
mod ops;
pub mod rpc;
mod rpc_extra;
mod session;
mod session_wire;
mod socket;
pub mod store;
pub mod structures;
mod supervisor;
#[cfg(feature = "token")]
mod token;

pub use client::{Client, SESSION_RENEW_BUFFER_SECS};
pub use config::{
    Config, ConfigBuilder, DEFAULT_HOST, DEFAULT_PORT, DEFAULT_REQUEST_TIMEOUT, SocketConfig,
    TransportKind,
};
pub use endpoint::Endpoint;
pub use error::{Error, ErrorKind, Result};
pub use event::{Event, Events};
pub use id::{ChannelId, ClanId, MessageId, UserId};
pub use secrecy::SecretString;
pub use session::Session;
pub use supervisor::ConnectionState;
#[cfg(feature = "token")]
pub use token::{
    AddTxResponse, Address, Amount, EphemeralKeyPair, NonceTag, ProveRequest, SendTokenRequest,
    ZkProof,
};

/// Wire types generated from the Mezon protocol definitions.
pub use mezon_protocol as protocol;

/// Crate version, useful for the `User-Agent` header.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
