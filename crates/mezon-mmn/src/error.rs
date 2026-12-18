//! Error type. Messages never contain secrets, user ids or addresses.

use std::fmt;
use std::time::Duration;

/// Which remote service produced an error.
///
/// ```
/// assert_eq!(mezon_mmn::Service::Zk.to_string(), "zk");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Service {
    /// The MMN JSON-RPC ledger API.
    Mmn,
    /// The ZK proof service.
    Zk,
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mmn => "mmn",
            Self::Zk => "zk",
        })
    }
}

/// The error type of every fallible operation in this crate.
///
/// ```
/// use mezon_mmn::{Address, Error};
///
/// let err = Address::parse("not-base58!").unwrap_err();
/// assert!(matches!(err, Error::InvalidAddress(_)));
/// assert!(!err.is_retryable());
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An argument or configuration value is invalid.
    #[error("invalid input: {0}")]
    InvalidInput(&'static str),

    /// A string is not a valid MMN address (base58 of 32 bytes).
    #[error("invalid address: {0}")]
    InvalidAddress(&'static str),

    /// Sender and recipient resolve to the same address.
    #[error("sender and recipient addresses are the same")]
    SameSenderRecipient,

    /// A token amount is zero, malformed or out of range.
    #[error("invalid amount: {0}")]
    InvalidAmount(&'static str),

    /// The operating system's random number generator failed.
    #[error("key generation failed")]
    KeyGeneration(#[source] getrandom::Error),

    /// A service answered with a non-success HTTP status.
    #[error("{service} http status {status}: {body_snippet}")]
    Http {
        /// Service that answered.
        service: Service,
        /// HTTP status code.
        status: u16,
        /// Up to 1 KiB of the response body, lossily decoded.
        body_snippet: String,
    },

    /// The MMN node returned a JSON-RPC error object.
    #[error("json-rpc error {code}: {message}")]
    JsonRpc {
        /// JSON-RPC error code.
        code: i64,
        /// Error message from the node.
        message: String,
        /// Optional `data` member of the error object.
        data: Option<serde_json::Value>,
    },

    /// `account.getcurrentnonce` answered with a non-empty `error` field.
    #[error("nonce query failed: {0}")]
    Nonce(String),

    /// `tx.addtx` answered `ok: false`.
    #[error("transaction rejected: {message}")]
    TxRejected {
        /// Server reason (the `message` of a JSON error string, or the raw text).
        message: String,
    },

    /// Transport failure (DNS, TLS, connect, reset).
    #[error("network error during {context}")]
    Network {
        /// What we were doing.
        context: &'static str,
        /// The underlying error, with the URL stripped.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// The request deadline elapsed.
    #[error("timed out after {0:?}")]
    Timeout(Duration),

    /// The peer sent a response we could not understand.
    #[error("protocol error: {0}")]
    Protocol(String),
}

impl Error {
    /// Whether retrying the same operation may succeed.
    ///
    /// ```
    /// use std::time::Duration;
    /// assert!(mezon_mmn::Error::Timeout(Duration::from_secs(1)).is_retryable());
    /// ```
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Network { .. } | Self::Timeout(_) => true,
            Self::Http { status, .. } => *status == 429 || *status >= 500,
            _ => false,
        }
    }
}

/// Result alias used across the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;
