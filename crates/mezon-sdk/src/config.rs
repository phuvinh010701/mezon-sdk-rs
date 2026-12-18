//! Client configuration and its builder. `build()` validates and performs no I/O.

use std::time::Duration;

use secrecy::SecretString;

use crate::endpoint::Endpoint;
use crate::error::{Error, Result};
use crate::id::UserId;

/// Default gateway host.
pub const DEFAULT_HOST: &str = "gw.mezon.ai";
/// Default gateway port.
pub const DEFAULT_PORT: u16 = 443;
/// Default per-request timeout (the TS and Python SDKs both use 7 s).
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_millis(7000);

/// Which realtime transport to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TransportKind {
    /// WebSocket when the session has a `ws_url`, otherwise TCP. WebSocket is the transport used by
    /// the Python, Go and Java SDKs in production.
    #[default]
    Auto,
    /// Always WebSocket.
    WebSocket,
    /// Always the "abridged" TCP transport (the TypeScript SDK's default; needs `tcp_url`).
    Tcp,
}

/// Realtime connection tunables. Defaults follow the TypeScript SDK (see docs/research/socket.md).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SocketConfig {
    /// Transport selection (default [`TransportKind::Auto`]).
    pub transport: TransportKind,
    /// Interval between application pings (default 15 s).
    pub heartbeat_interval: Duration,
    /// Time to wait for a pong before the connection is declared dead (default 15 s).
    pub heartbeat_timeout: Duration,
    /// Default deadline for a realtime request (default 10 s).
    pub send_timeout: Duration,
    /// Deadline for establishing the connection (default 30 s).
    pub connect_timeout: Duration,
    /// Outgoing messages allowed per `rate_period` (default 80).
    pub rate_limit: usize,
    /// Window of the outgoing rate limit (default 1 s).
    pub rate_period: Duration,
    /// Capacity of the event broadcast buffer; slow subscribers lose the oldest events (default 1024).
    pub event_capacity: usize,
    /// First reconnect delay (default 5 s).
    pub reconnect_min_delay: Duration,
    /// Maximum reconnect delay (default 60 s).
    pub reconnect_max_delay: Duration,
    /// Give up after this many consecutive failed reconnects (default: never).
    pub reconnect_max_attempts: Option<u32>,
}

impl Default for SocketConfig {
    fn default() -> Self {
        Self {
            transport: TransportKind::Auto,
            heartbeat_interval: Duration::from_secs(15),
            heartbeat_timeout: Duration::from_secs(15),
            send_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(30),
            rate_limit: 80,
            rate_period: Duration::from_secs(1),
            event_capacity: 1024,
            reconnect_min_delay: Duration::from_secs(5),
            reconnect_max_delay: Duration::from_secs(60),
            reconnect_max_attempts: None,
        }
    }
}

/// Validated client configuration.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Config {
    /// Bot (application) id.
    pub client_id: UserId,
    pub(crate) api_key: SecretString,
    /// Login endpoint (`gw.mezon.ai:443` by default).
    pub login: Endpoint,
    /// Per-request deadline.
    pub request_timeout: Duration,
    /// Permit plain `http`/`ws` endpoints (tests, local servers). Off by default.
    pub allow_insecure: bool,
    /// Whether scheme-less server endpoints are treated as TLS.
    pub use_ssl: bool,
    /// Value for the `User-Agent` header.
    pub user_agent: String,
    /// Realtime connection tunables.
    pub socket: SocketConfig,
    /// Base URL of the AI-agent event server (SSE).
    pub agent_event_url: String,
    /// URL of the play-media endpoint.
    pub media_api_url: String,
    /// MMN JSON-RPC endpoint used by the `token` feature.
    pub mmn_url: String,
    /// ZK proof service endpoint used by the `token` feature.
    pub zk_url: String,
}

/// Builder for [`Config`].
#[derive(Debug, Clone)]
pub struct ConfigBuilder {
    client_id: Option<UserId>,
    api_key: Option<SecretString>,
    host: String,
    port: u16,
    use_ssl: bool,
    allow_insecure: bool,
    request_timeout: Duration,
    user_agent: Option<String>,
    socket: SocketConfig,
    agent_event_url: Option<String>,
    media_api_url: Option<String>,
    mmn_url: Option<String>,
    zk_url: Option<String>,
}

impl Default for ConfigBuilder {
    fn default() -> Self {
        Self {
            client_id: None,
            api_key: None,
            host: DEFAULT_HOST.into(),
            port: DEFAULT_PORT,
            use_ssl: true,
            allow_insecure: false,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            user_agent: None,
            socket: SocketConfig::default(),
            agent_event_url: None,
            media_api_url: None,
            mmn_url: None,
            zk_url: None,
        }
    }
}

impl Config {
    /// Start a builder.
    #[must_use]
    pub fn builder() -> ConfigBuilder {
        ConfigBuilder::default()
    }
}

impl ConfigBuilder {
    /// Bot id (required).
    #[must_use]
    pub fn client_id(mut self, id: impl Into<UserId>) -> Self {
        self.client_id = Some(id.into());
        self
    }

    /// Bot API key (required). Never logged.
    #[must_use]
    pub fn api_key(mut self, key: impl Into<SecretString>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    /// Gateway host (default `gw.mezon.ai`).
    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.host = host.into();
        self
    }

    /// Gateway port (default 443).
    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Use TLS for the login endpoint and scheme-less server endpoints (default true).
    #[must_use]
    pub fn use_ssl(mut self, on: bool) -> Self {
        self.use_ssl = on;
        self
    }

    /// Allow plain-text endpoints. Disabled by default; intended for tests.
    #[must_use]
    pub fn allow_insecure(mut self, on: bool) -> Self {
        self.allow_insecure = on;
        self
    }

    /// Per-request deadline (default 7 s, must be non-zero).
    #[must_use]
    pub fn request_timeout(mut self, d: Duration) -> Self {
        self.request_timeout = d;
        self
    }

    /// Override the `User-Agent` header.
    #[must_use]
    pub fn user_agent(mut self, ua: impl Into<String>) -> Self {
        self.user_agent = Some(ua.into());
        self
    }

    /// Realtime connection tunables.
    #[must_use]
    pub fn socket(mut self, socket: SocketConfig) -> Self {
        self.socket = socket;
        self
    }

    /// Override the AI-agent event server base URL (default: the public agent dashboard).
    #[must_use]
    pub fn agent_event_url(mut self, url: impl Into<String>) -> Self {
        self.agent_event_url = Some(url.into());
        self
    }

    /// Override the play-media endpoint (default: the public media server).
    #[must_use]
    pub fn media_api_url(mut self, url: impl Into<String>) -> Self {
        self.media_api_url = Some(url.into());
        self
    }

    /// Override the MMN JSON-RPC endpoint (`token` feature).
    #[must_use]
    pub fn mmn_url(mut self, url: impl Into<String>) -> Self {
        self.mmn_url = Some(url.into());
        self
    }

    /// Override the ZK proof service endpoint (`token` feature).
    #[must_use]
    pub fn zk_url(mut self, url: impl Into<String>) -> Self {
        self.zk_url = Some(url.into());
        self
    }

    /// Validate and build.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] when a required field is missing or a value is invalid.
    pub fn build(self) -> Result<Config> {
        use secrecy::ExposeSecret as _;
        let client_id = self
            .client_id
            .ok_or_else(|| Error::InvalidInput("client_id is required".into()))?;
        if client_id.get() <= 0 {
            return Err(Error::InvalidInput("client_id must be positive".into()));
        }
        let api_key = self
            .api_key
            .ok_or_else(|| Error::InvalidInput("api_key is required".into()))?;
        if api_key.expose_secret().trim().is_empty() {
            return Err(Error::InvalidInput("api_key must not be empty".into()));
        }
        if self.request_timeout.is_zero() {
            return Err(Error::InvalidInput(
                "request_timeout must be non-zero".into(),
            ));
        }
        let s = &self.socket;
        if s.heartbeat_interval.is_zero()
            || s.heartbeat_timeout.is_zero()
            || s.send_timeout.is_zero()
            || s.connect_timeout.is_zero()
        {
            return Err(Error::InvalidInput(
                "socket timeouts must be non-zero".into(),
            ));
        }
        if s.rate_limit == 0 || s.rate_period.is_zero() || s.event_capacity == 0 {
            return Err(Error::InvalidInput(
                "socket rate_limit, rate_period and event_capacity must be non-zero".into(),
            ));
        }
        if s.reconnect_min_delay.is_zero() || s.reconnect_max_delay < s.reconnect_min_delay {
            return Err(Error::InvalidInput(
                "reconnect delays must satisfy 0 < min <= max".into(),
            ));
        }
        let scheme = if self.use_ssl { "https" } else { "http" };
        let login = Endpoint::parse(
            &format!("{scheme}://{}:{}", self.host, self.port),
            self.use_ssl,
            self.allow_insecure,
        )?;
        Ok(Config {
            mmn_url: self
                .mmn_url
                .unwrap_or_else(|| "https://dong.mezon.ai/mmn-api/".to_owned()),
            zk_url: self
                .zk_url
                .unwrap_or_else(|| "https://dong.mezon.ai/zk-api/".to_owned()),
            agent_event_url: self
                .agent_event_url
                .unwrap_or_else(|| crate::agent::DEFAULT_AGENT_EVENT_URL.to_owned()),
            media_api_url: self
                .media_api_url
                .unwrap_or_else(|| crate::agent::DEFAULT_PLAY_MEDIA_URL.to_owned()),
            socket: self.socket,
            client_id,
            api_key,
            login,
            request_timeout: self.request_timeout,
            allow_insecure: self.allow_insecure,
            use_ssl: self.use_ssl,
            user_agent: self
                .user_agent
                .unwrap_or_else(|| format!("mezon-sdk-rs/{}", env!("CARGO_PKG_VERSION"))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> ConfigBuilder {
        Config::builder()
            .client_id(UserId(1))
            .api_key(SecretString::from("k".to_owned()))
    }

    #[test]
    fn defaults() {
        let c = ok().build().unwrap();
        assert_eq!(c.login.http_base(), "https://gw.mezon.ai:443");
        assert_eq!(c.request_timeout, DEFAULT_REQUEST_TIMEOUT);
    }

    #[test]
    fn validation() {
        assert!(Config::builder().build().is_err());
        assert!(ok().client_id(UserId(0)).build().is_err());
        assert!(
            ok().api_key(SecretString::from(" ".to_owned()))
                .build()
                .is_err()
        );
        assert!(ok().request_timeout(Duration::ZERO).build().is_err());
        assert!(
            ok().use_ssl(false).build().is_err(),
            "insecure needs allow_insecure"
        );
        assert!(ok().use_ssl(false).allow_insecure(true).build().is_ok());
    }

    #[test]
    fn debug_hides_api_key() {
        let c = Config::builder()
            .client_id(UserId(1))
            .api_key(SecretString::from("super-secret-key".to_owned()))
            .build()
            .unwrap();
        assert!(!format!("{c:?}").contains("super-secret-key"));
    }
}
