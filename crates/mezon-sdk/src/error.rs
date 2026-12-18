//! Error types. One public enum, a coarse [`ErrorKind`] for programmatic handling (ADR-0006).

use std::time::Duration;

/// Coarse classification of an [`Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Bad credentials or expired session.
    Auth,
    /// Could not reach the server or the connection failed.
    Network,
    /// A deadline elapsed.
    Timeout,
    /// The connection was lost while a request was pending.
    Disconnected,
    /// The server answered with an error.
    Server,
    /// The peer sent something we could not understand.
    Protocol,
    /// Throttled by the server or the local limiter.
    RateLimited,
    /// The caller passed an invalid argument or configuration.
    InvalidInput,
    /// The client was shut down.
    Closed,
}

/// The error type for every fallible SDK operation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Invalid configuration or argument.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// Authentication was rejected or the session cannot be renewed.
    #[error("authentication failed: {0}")]
    Auth(String),

    /// HTTP-level failure with the server's status and a bounded body snippet.
    #[error("http status {status}: {body_snippet}")]
    Http {
        /// HTTP status code.
        status: u16,
        /// Up to 1 KiB of the response body, lossily decoded. Never contains request secrets.
        body_snippet: String,
    },

    /// Transport failure (DNS, TLS, connect, reset).
    #[error("network error during {context}")]
    Network {
        /// What we were doing.
        context: &'static str,
        /// The underlying error, with any URL stripped.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// A deadline elapsed.
    #[error("timed out after {0:?}")]
    Timeout(Duration),

    /// The connection dropped while the request was pending.
    #[error("disconnected")]
    Disconnected,

    /// The server returned an error code over the realtime channel.
    #[error("server error {code}: {message}")]
    Server {
        /// Server code.
        code: i32,
        /// Server message.
        message: String,
    },

    /// Malformed data from the peer.
    #[error("protocol error: {0}")]
    Protocol(String),

    /// Throttled; retry after the given delay when known.
    #[error("rate limited (retry after {retry_after:?})")]
    RateLimited {
        /// Server-provided delay, if any.
        retry_after: Option<Duration>,
    },

    /// The client has been shut down.
    #[error("client closed")]
    Closed,

    /// A token transfer failed (MMN ledger or ZK service).
    #[error("token transfer failed: {0}")]
    Token(String),
}

impl Error {
    /// Coarse classification.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::InvalidInput(_) => ErrorKind::InvalidInput,
            Self::Auth(_)
            | Self::Http {
                status: 401 | 403, ..
            } => ErrorKind::Auth,
            Self::Http { status: 429, .. } | Self::RateLimited { .. } => ErrorKind::RateLimited,
            Self::Http { .. } | Self::Server { .. } | Self::Token(_) => ErrorKind::Server,
            Self::Network { .. } => ErrorKind::Network,
            Self::Timeout(_) => ErrorKind::Timeout,
            Self::Disconnected => ErrorKind::Disconnected,
            Self::Protocol(_) => ErrorKind::Protocol,
            Self::Closed => ErrorKind::Closed,
        }
    }

    /// Whether retrying the same operation may succeed.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Network { .. }
            | Self::Timeout(_)
            | Self::Disconnected
            | Self::RateLimited { .. } => true,
            Self::Http { status, .. } => *status == 429 || *status >= 500,
            _ => false,
        }
    }

    pub(crate) fn network(context: &'static str, e: reqwest::Error) -> Self {
        Self::Network {
            context,
            source: Box::new(e.without_url()),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Network {
            context: "i/o",
            source: Box::new(e),
        }
    }
}

/// Result alias used across the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert_eq!(
            Error::Http {
                status: 401,
                body_snippet: String::new()
            }
            .kind(),
            ErrorKind::Auth
        );
        assert_eq!(
            Error::Http {
                status: 503,
                body_snippet: String::new()
            }
            .kind(),
            ErrorKind::Server
        );
        assert!(
            Error::Http {
                status: 503,
                body_snippet: String::new()
            }
            .is_retryable()
        );
        assert!(
            !Error::Http {
                status: 400,
                body_snippet: String::new()
            }
            .is_retryable()
        );
        assert!(Error::Disconnected.is_retryable());
        assert!(!Error::Closed.is_retryable());
    }
}
