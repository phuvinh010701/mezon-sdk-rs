//! AI-agent SSE connection manager (docs/research/sse-voice.md sections 1.1, 1.2, 1.5).
//!
//! One supervisor task per manager: connect, stream, parse, publish; on any failure emit a
//! redacted [`SseLifecycle::Error`], wait `min(base * 2^n, max) + jitter` and try again until
//! stopped. The API key travels in the query string, so the URL is never logged, formatted with
//! `Debug` or put in an error.

use std::hash::{BuildHasher as _, Hasher as _};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use reqwest::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use secrecy::{ExposeSecret as _, SecretString};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use url::Url;

use super::payload::{AgentEvent, SseLifecycle};
use super::sse::{SseEvent, SseParser};
use crate::error::{Error, Result};

/// Default agent event server (TS `agentEventUrl` default).
pub const DEFAULT_AGENT_EVENT_URL: &str = "https://agent-dashboard.nccsoft.vn/";
/// Fixed SSE path on the agent event server.
pub const AGENT_SSE_PATH: &str = "api/sse/metadata";

const REDACTED: &str = "[REDACTED]";

/// Configuration of an [`AgentSseManager`].
///
/// ```
/// use std::time::Duration;
/// use mezon_sdk::agent::AgentSseConfig;
///
/// let base = url::Url::parse("https://agent.example.com/").unwrap();
/// let mut config = AgentSseConfig::new(base, "1234", "api-key".to_owned().into());
/// config.idle_timeout = Some(Duration::from_secs(60));
/// assert!(!format!("{config:?}").contains("api-key"));
/// ```
#[derive(Clone)]
#[non_exhaustive]
pub struct AgentSseConfig {
    /// Server base URL (one trailing `/` is ignored).
    pub base_url: Url,
    /// Path appended to the base (default [`AGENT_SSE_PATH`]).
    pub path: String,
    /// `appid` query value: the bot id in decimal.
    pub app_id: String,
    /// `token` query value: the bot API key.
    pub token: SecretString,
    /// Extra query parameters appended after `appid` and `token`.
    pub query: Vec<(String, String)>,
    /// Extra request headers (values are treated as sensitive).
    pub headers: Vec<(String, String)>,
    /// Reconnect after failures (default `true`).
    pub auto_reconnect: bool,
    /// Base reconnect delay (default 3 s).
    pub reconnect_delay: Duration,
    /// Cap of the exponential part of the delay (default 30 s).
    pub max_reconnect_delay: Duration,
    /// Upper bound (exclusive) of the random jitter added to each delay (default 1 s).
    pub max_jitter: Duration,
    /// Give up after this many consecutive failed attempts; `0` = never (default).
    pub max_attempts: u32,
    /// TCP/TLS connect timeout (default 10 s). There is deliberately no total request timeout.
    pub connect_timeout: Duration,
    /// Reconnect when no bytes (comments included) arrive for this long (default 90 s).
    pub idle_timeout: Option<Duration>,
    /// `User-Agent` header; `None` keeps reqwest's default.
    pub user_agent: Option<String>,
}

impl AgentSseConfig {
    /// A config with the reference defaults (unlimited reconnects, 3 s base delay).
    #[must_use]
    pub fn new(base_url: Url, app_id: impl Into<String>, token: SecretString) -> Self {
        Self {
            base_url,
            path: AGENT_SSE_PATH.to_owned(),
            app_id: app_id.into(),
            token,
            query: Vec::new(),
            headers: Vec::new(),
            auto_reconnect: true,
            reconnect_delay: Duration::from_secs(3),
            max_reconnect_delay: Duration::from_secs(30),
            max_jitter: Duration::from_secs(1),
            max_attempts: 0,
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Some(Duration::from_secs(90)),
            user_agent: None,
        }
    }
}

impl std::fmt::Debug for AgentSseConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentSseConfig")
            .field("base_url", &self.base_url.as_str())
            .field("path", &self.path)
            .field("app_id", &self.app_id)
            .field("token", &REDACTED)
            .field(
                "query_keys",
                &self.query.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            )
            .field(
                "header_names",
                &self.headers.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            )
            .field("auto_reconnect", &self.auto_reconnect)
            .field("reconnect_delay", &self.reconnect_delay)
            .field("max_reconnect_delay", &self.max_reconnect_delay)
            .field("max_jitter", &self.max_jitter)
            .field("max_attempts", &self.max_attempts)
            .field("connect_timeout", &self.connect_timeout)
            .field("idle_timeout", &self.idle_timeout)
            .finish_non_exhaustive()
    }
}

/// Coarse state of an [`AgentSseManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SseState {
    /// Not started, or stopped.
    Idle,
    /// Sending the request.
    Connecting,
    /// Streaming.
    Open,
    /// Waiting before the next attempt.
    Reconnecting,
}

impl SseState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Connecting,
            2 => Self::Open,
            3 => Self::Reconnecting,
            _ => Self::Idle,
        }
    }
}

/// JavaScript `encodeURIComponent`: everything but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is
/// percent-encoded (space becomes `%20`, matching the TS reference).
fn encode_uri_component(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Build the stream URL: base with one trailing `/` removed, `/` + path without its leading
/// `/`, then `?appid=…&token=…` and the extra query pairs.
pub(crate) fn build_url(config: &AgentSseConfig) -> Result<Url> {
    if config.app_id.is_empty() {
        return Err(Error::InvalidInput("agent sse: app id is empty".into()));
    }
    if config.token.expose_secret().is_empty() {
        return Err(Error::InvalidInput("agent sse: token is empty".into()));
    }
    let mut base = config.base_url.clone();
    base.set_query(None);
    base.set_fragment(None);
    let base = base.as_str();
    let base = base.strip_suffix('/').unwrap_or(base);
    let path = config.path.strip_prefix('/').unwrap_or(&config.path);
    let mut url = Url::parse(&format!("{base}/{path}"))
        .map_err(|e| Error::InvalidInput(format!("agent sse url: {e}")))?;
    let mut query = format!(
        "appid={}&token={}",
        encode_uri_component(&config.app_id),
        encode_uri_component(config.token.expose_secret())
    );
    for (k, v) in &config.query {
        query.push('&');
        query.push_str(&encode_uri_component(k));
        query.push('=');
        query.push_str(&encode_uri_component(v));
    }
    url.set_query(Some(&query));
    Ok(url)
}

/// Remove the token from `text`: its raw and percent-encoded forms, and any
/// `?token=…`/`&token=…` query value (case-insensitive, TS regex `([?&]token=)[^&\s]+`).
pub(crate) fn redact(text: &str, token: &str) -> String {
    let mut s = text.to_owned();
    if !token.is_empty() {
        s = s.replace(token, REDACTED);
        let encoded = encode_uri_component(token);
        if encoded != token {
            s = s.replace(&encoded, REDACTED);
        }
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        let is_key = matches!(bytes.get(i), Some(b'?' | b'&'))
            && bytes
                .get(i + 1..i + 7)
                .is_some_and(|k| k.eq_ignore_ascii_case(b"token="));
        if is_key {
            let start = i + 7;
            let end = bytes
                .get(start..)
                .and_then(|rest| {
                    rest.iter()
                        .position(|b| *b == b'&' || b.is_ascii_whitespace())
                })
                .map_or(bytes.len(), |p| start + p);
            if end > start && s.get(start..end).is_none_or(|v| v != REDACTED) {
                out.push_str(s.get(copied..start).unwrap_or_default());
                out.push_str(REDACTED);
                copied = end;
            }
            i = end.max(start);
        } else {
            i += 1;
        }
    }
    out.push_str(s.get(copied..).unwrap_or_default());
    out
}

/// `min(base * 2^attempts, max) + jitter` (attempts read before increment).
pub(crate) fn backoff_delay(
    base: Duration,
    max: Duration,
    attempts: u32,
    jitter: Duration,
) -> Duration {
    let exp = 2u32.checked_pow(attempts).unwrap_or(u32::MAX);
    base.saturating_mul(exp).min(max).saturating_add(jitter)
}

/// Uniform-ish jitter in `[0, max)` from the std per-process random hasher keys.
fn random_jitter(max: Duration) -> Duration {
    let max_ms = u64::try_from(max.as_millis()).unwrap_or(u64::MAX);
    if max_ms == 0 {
        return Duration::ZERO;
    }
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(max_ms);
    Duration::from_millis(h.finish() % max_ms)
}

struct Shared {
    url: Url,
    token: SecretString,
    headers: HeaderMap,
    client: reqwest::Client,
    config: AgentSseConfig,
    tx: broadcast::Sender<AgentEvent>,
    state: AtomicU8,
}

impl Shared {
    fn set_state(&self, s: SseState) {
        let v = match s {
            SseState::Idle => 0,
            SseState::Connecting => 1,
            SseState::Open => 2,
            SseState::Reconnecting => 3,
        };
        self.state.store(v, Ordering::Release);
    }

    fn emit(&self, ev: AgentEvent) {
        // No receiver is not an error: events are fire-and-forget.
        let _ = self.tx.send(ev);
    }

    fn redact(&self, text: &str) -> String {
        redact(text, self.token.expose_secret())
    }
}

struct Failure {
    message: String,
    status: Option<u16>,
}

struct Current {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

/// Owns the AI-agent SSE connection and publishes [`AgentEvent`]s to a broadcast channel.
///
/// At most one connection exists per manager. All tasks are tracked and stop on
/// [`AgentSseManager::stop`], [`AgentSseManager::shutdown`] or drop.
///
/// ```no_run
/// use mezon_sdk::agent::{AgentEvent, AgentSseConfig, AgentSseManager};
///
/// # async fn demo() -> mezon_sdk::Result<()> {
/// let base = url::Url::parse(mezon_sdk::agent::DEFAULT_AGENT_EVENT_URL).unwrap();
/// let (tx, mut rx) = tokio::sync::broadcast::channel(64);
/// let manager = AgentSseManager::new(AgentSseConfig::new(base, "1234", "api-key".to_owned().into()), tx)?;
/// manager.connect()?;
/// while let Ok(event) = rx.recv().await {
///     if let AgentEvent::SessionStarted(e) = event {
///         tracing::info!(room = %e.room.room_name, "agent session started");
///     }
/// }
/// manager.shutdown().await;
/// # Ok(()) }
/// ```
pub struct AgentSseManager {
    shared: Arc<Shared>,
    root: CancellationToken,
    tracker: TaskTracker,
    current: Mutex<Option<Current>>,
}

impl std::fmt::Debug for AgentSseManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentSseManager")
            .field("app_id", &self.shared.config.app_id)
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl AgentSseManager {
    /// Validate `config` and build the HTTP client. Does not connect.
    pub fn new(config: AgentSseConfig, tx: broadcast::Sender<AgentEvent>) -> Result<Self> {
        let url = build_url(&config)?;
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        for (k, v) in &config.headers {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
                Error::InvalidInput(format!("agent sse: invalid header name {k:?}"))
            })?;
            let mut value = HeaderValue::from_str(v).map_err(|_| {
                Error::InvalidInput(format!("agent sse: invalid value for header {k:?}"))
            })?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        let mut builder = reqwest::Client::builder()
            .connect_timeout(config.connect_timeout)
            .redirect(reqwest::redirect::Policy::none());
        if let Some(ua) = &config.user_agent {
            builder = builder.user_agent(ua.clone());
        }
        let client = builder
            .build()
            .map_err(|e| Error::network("building agent sse client", e))?;
        Ok(Self {
            shared: Arc::new(Shared {
                url,
                token: config.token.clone(),
                headers,
                client,
                config,
                tx,
                state: AtomicU8::new(0),
            }),
            root: CancellationToken::new(),
            tracker: TaskTracker::new(),
            current: Mutex::new(None),
        })
    }

    /// Current state.
    pub fn state(&self) -> SseState {
        SseState::from_u8(self.shared.state.load(Ordering::Acquire))
    }

    /// Whether the stream is open.
    pub fn is_connected(&self) -> bool {
        self.state() == SseState::Open
    }

    /// Start streaming. Idempotent: while a connection is being made or is open this is a no-op;
    /// while waiting to reconnect it skips the wait and reconnects now. The previous attempt is
    /// fully torn down before the next request, so there is never a duplicate connection
    /// (the server kicks duplicates per app id).
    ///
    /// Must be called inside a tokio runtime.
    pub fn connect(&self) -> Result<()> {
        if self.root.is_cancelled() {
            return Err(Error::Closed);
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return Err(Error::InvalidInput(
                "agent sse: connect must be called inside a tokio runtime".into(),
            ));
        }
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cur) = current.as_ref()
            && !cur.handle.is_finished()
            && matches!(self.state(), SseState::Connecting | SseState::Open)
        {
            return Ok(());
        }
        let previous = current.take();
        if let Some(prev) = &previous {
            prev.cancel.cancel();
        }
        self.shared.set_state(SseState::Connecting);
        let cancel = self.root.child_token();
        let shared = Arc::clone(&self.shared);
        let token = cancel.clone();
        let handle = self.tracker.spawn(async move {
            if let Some(prev) = previous {
                let _ = prev.handle.await;
            }
            supervise(&shared, &token).await;
        });
        *current = Some(Current { cancel, handle });
        Ok(())
    }

    /// Close the stream and stop reconnecting. Emits [`SseLifecycle::Closed`] if it was running.
    pub async fn stop(&self) {
        let current = self
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(cur) = current {
            cur.cancel.cancel();
            let finished_on_its_own = cur.handle.is_finished();
            let _ = cur.handle.await;
            self.shared.set_state(SseState::Idle);
            if !finished_on_its_own {
                self.shared
                    .emit(AgentEvent::Lifecycle(SseLifecycle::Closed));
            }
        }
    }

    /// [`stop`](Self::stop), then wait for every task. Further [`connect`](Self::connect) calls
    /// fail with [`Error::Closed`].
    pub async fn shutdown(&self) {
        self.stop().await;
        self.root.cancel();
        self.tracker.close();
        self.tracker.wait().await;
    }
}

impl Drop for AgentSseManager {
    fn drop(&mut self) {
        self.root.cancel();
    }
}

async fn supervise(shared: &Shared, cancel: &CancellationToken) {
    let cfg = &shared.config;
    let mut attempts: u32 = 0;
    let mut reason: Option<String> = None;
    loop {
        shared.set_state(SseState::Connecting);
        let failure = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            f = run_once(shared, &mut attempts, &mut reason) => f,
        };
        let message = shared.redact(&failure.message);
        tracing::warn!(status = failure.status, attempt = attempts, error = %message, "agent sse connection failed");
        shared.emit(AgentEvent::Lifecycle(SseLifecycle::Error {
            message,
            status: failure.status,
        }));
        if !cfg.auto_reconnect || (cfg.max_attempts != 0 && attempts >= cfg.max_attempts) {
            shared.set_state(SseState::Idle);
            shared.emit(AgentEvent::Lifecycle(SseLifecycle::Closed));
            return;
        }
        let delay = backoff_delay(
            cfg.reconnect_delay,
            cfg.max_reconnect_delay,
            attempts,
            random_jitter(cfg.max_jitter),
        );
        attempts = attempts.saturating_add(1);
        tracing::debug!(
            attempt = attempts,
            delay_ms = delay.as_millis(),
            "agent sse reconnect scheduled"
        );
        shared.set_state(SseState::Reconnecting);
        shared.emit(AgentEvent::Lifecycle(SseLifecycle::Reconnecting {
            attempt: attempts,
            max_attempts: cfg.max_attempts,
            delay,
        }));
        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(delay) => {}
        }
    }
}

fn transport_failure(e: reqwest::Error, reason: Option<&String>) -> Failure {
    let status = e.status().map(|s| s.as_u16());
    let message = match (status, reason) {
        (None, Some(r)) => r.clone(),
        _ => e.without_url().to_string(),
    };
    Failure { message, status }
}

async fn run_once(shared: &Shared, attempts: &mut u32, reason: &mut Option<String>) -> Failure {
    let request = shared
        .client
        .get(shared.url.clone())
        .headers(shared.headers.clone());
    let mut resp = match request.send().await {
        Ok(r) => r,
        Err(e) => return transport_failure(e, reason.as_ref()),
    };
    let status = resp.status();
    if !status.is_success() {
        let message = match status.canonical_reason() {
            Some(text) => format!("status={} {text}", status.as_u16()),
            None => format!("status={}", status.as_u16()),
        };
        return Failure {
            message,
            status: Some(status.as_u16()),
        };
    }
    let is_sse = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/event-stream"))
        });
    if !is_sse {
        return Failure {
            message: "unexpected content type (expected text/event-stream)".into(),
            status: Some(status.as_u16()),
        };
    }
    if *attempts > 0 {
        shared.emit(AgentEvent::Lifecycle(SseLifecycle::Reconnected));
    }
    shared.set_state(SseState::Open);
    shared.emit(AgentEvent::Lifecycle(SseLifecycle::Open));
    tracing::debug!("agent sse stream open");
    *attempts = 0;
    *reason = None;

    let mut parser = SseParser::new();
    let mut events = Vec::new();
    loop {
        let next = match shared.config.idle_timeout {
            Some(idle) => match tokio::time::timeout(idle, resp.chunk()).await {
                Ok(r) => r,
                Err(_) => {
                    return Failure {
                        message: format!("no data received for {idle:?}"),
                        status: None,
                    };
                }
            },
            None => resp.chunk().await,
        };
        match next {
            Ok(Some(bytes)) => {
                let parsed = parser.feed(&bytes, &mut events);
                for ev in events.drain(..) {
                    handle_event(shared, &ev, reason);
                }
                if let Err(e) = parsed {
                    return Failure {
                        message: e.to_string(),
                        status: None,
                    };
                }
            }
            Ok(None) => {
                return Failure {
                    message: reason
                        .clone()
                        .unwrap_or_else(|| "SSE connection error".to_owned()),
                    status: None,
                };
            }
            Err(e) => return transport_failure(e, reason.as_ref()),
        }
    }
}

fn handle_event(shared: &Shared, ev: &SseEvent, reason: &mut Option<String>) {
    if ev.is_message() {
        match AgentEvent::from_sse_data(&ev.data) {
            Ok(Some(agent)) => shared.emit(agent),
            Ok(None) => tracing::trace!("agent sse message without a known event_type"),
            Err(e) => {
                tracing::warn!(error = %e, len = ev.data.len(), "dropping invalid agent sse message");
            }
        }
    } else if ev.event == "disconnect" {
        *reason = disconnect_reason(&ev.data);
        tracing::debug!(reason = reason.as_deref(), "agent sse disconnect event");
    } else {
        tracing::trace!(event = %ev.event, "ignoring named agent sse event");
    }
}

/// JSON `.message` trimmed, else the raw data trimmed, else none.
fn disconnect_reason(data: &str) -> Option<String> {
    let from_json = serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .and_then(|v| v.get("message")?.as_str().map(|s| s.trim().to_owned()))
        .filter(|s| !s.is_empty());
    from_json.or_else(|| Some(data.trim().to_owned()).filter(|s| !s.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(base: &str, token: &str) -> AgentSseConfig {
        AgentSseConfig::new(
            Url::parse(base).unwrap(),
            "1",
            SecretString::from(token.to_owned()),
        )
    }

    #[test]
    fn url_matches_reference_vector() {
        let url = build_url(&cfg("https://agent.example.com/", "key")).unwrap();
        assert_eq!(
            url.as_str(),
            "https://agent.example.com/api/sse/metadata?appid=1&token=key"
        );
        let url = build_url(&cfg("https://agent.example.com", "key")).unwrap();
        assert_eq!(
            url.as_str(),
            "https://agent.example.com/api/sse/metadata?appid=1&token=key"
        );
    }

    #[test]
    fn url_encodes_like_encode_uri_component() {
        let mut c = cfg("https://h.example/base//", "a b&c=d+é");
        c.path = "/x".into();
        c.query.push(("k".into(), "v w".into()));
        let url = build_url(&c).unwrap();
        assert_eq!(
            url.as_str(),
            "https://h.example/base//x?appid=1&token=a%20b%26c%3Dd%2B%C3%A9&k=v%20w"
        );
    }

    #[test]
    fn empty_credentials_are_rejected() {
        assert!(matches!(
            build_url(&cfg("https://h.example", "")),
            Err(Error::InvalidInput(_))
        ));
        let mut c = cfg("https://h.example", "k");
        c.app_id.clear();
        assert!(matches!(build_url(&c), Err(Error::InvalidInput(_))));
    }

    #[test]
    fn redaction() {
        assert_eq!(
            redact("GET https://h/x?appid=1&token=s3cr%20et failed", "nope"),
            "GET https://h/x?appid=1&token=[REDACTED] failed"
        );
        assert_eq!(
            redact("a ?TOKEN=abc&x=1 b", ""),
            "a ?TOKEN=[REDACTED]&x=1 b"
        );
        assert_eq!(
            redact("raw s3cr et and s3cr%20et", "s3cr et"),
            "raw [REDACTED] and [REDACTED]"
        );
        assert_eq!(redact("&token= x", ""), "&token= x");
        assert_eq!(redact("ünïcode?token=é€x", ""), "ünïcode?token=[REDACTED]");
        assert_eq!(redact("nothing", "k"), "nothing");
    }

    #[test]
    fn backoff_schedule() {
        let base = Duration::from_secs(3);
        let max = Duration::from_secs(30);
        let got: Vec<u64> = (0..8)
            .map(|n| backoff_delay(base, max, n, Duration::ZERO).as_secs())
            .collect();
        assert_eq!(got, [3, 6, 12, 24, 30, 30, 30, 30]);
        assert_eq!(
            backoff_delay(base, max, 200, Duration::from_millis(999)),
            Duration::from_millis(30_999)
        );
        for _ in 0..100 {
            assert!(random_jitter(Duration::from_secs(1)) < Duration::from_secs(1));
        }
        assert_eq!(random_jitter(Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn disconnect_reasons() {
        assert_eq!(
            disconnect_reason(r#"{"message":" Duplicate connection from same appid "}"#).as_deref(),
            Some("Duplicate connection from same appid")
        );
        assert_eq!(disconnect_reason("  bye ").as_deref(), Some("bye"));
        assert_eq!(disconnect_reason("  "), None);
        assert_eq!(
            disconnect_reason(r#"{"message":""}"#).as_deref(),
            Some(r#"{"message":""}"#)
        );
    }

    #[test]
    fn debug_never_shows_the_token() {
        let c = cfg("https://h.example", "sekret-token");
        assert!(!format!("{c:?}").contains("sekret-token"));
    }
}
