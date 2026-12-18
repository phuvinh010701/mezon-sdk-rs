//! The connection supervisor: one task owning connect → run → backoff → reconnect (ADR-0008).
//!
//! Recovery follows the TypeScript SDK (`handleReconnectSocket`): an authentication failure or a
//! connection the server drops right away forces one re-authentication before auth is treated as
//! fatal, and a failed connect asks the gateway for a healthy endpoint (`GET /v2/healthy/endpoint`,
//! at most every 15 s), retrying at once when the endpoint changed or the session was renewed.

use std::sync::Arc;

use backon::{BackoffBuilder as _, ExponentialBuilder};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};

use crate::client::Inner;
use crate::config::TransportKind;
use crate::endpoint::Endpoint;
use crate::error::{Error, ErrorKind, Result};
use crate::event::Event;
use crate::http::{Healthy, HealthyThrottle, Http};
use crate::session::Session;
use crate::socket::connection::Connection;
use crate::socket::{tcp, ws};

/// Observable connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionState {
    /// Not started.
    Idle,
    /// Establishing a connection.
    Connecting,
    /// Live.
    Connected,
    /// Waiting before reconnecting (`attempt` consecutive failures so far).
    Backoff {
        /// Consecutive failures.
        attempt: u32,
    },
    /// Terminal: shut down or a fatal error occurred (see [`crate::Client::connect`]).
    Closed,
}

/// Errors that retrying cannot fix.
fn is_fatal(e: &Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::Auth | ErrorKind::InvalidInput | ErrorKind::Closed
    )
}

/// Endpoints learnt from the healthy-endpoint query, valid for the session they were applied to.
/// A re-authentication brings fresh endpoints, so a newer session drops the patch.
#[derive(Debug, Default)]
struct Patch(Option<(Arc<Session>, Arc<Session>)>);

impl Patch {
    fn apply(&self, current: Arc<Session>) -> Arc<Session> {
        match &self.0 {
            Some((base, patched)) if Arc::ptr_eq(base, &current) => Arc::clone(patched),
            _ => current,
        }
    }
}

/// Which step of a connection attempt failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Getting a session (authenticate): an auth error here means bad credentials.
    Session,
    /// Opening the transport: an auth error here means the session token was refused.
    Transport,
}

async fn connect_once(
    inner: &Arc<Inner>,
    patch: &Patch,
) -> std::result::Result<(Connection, tokio_util::sync::CancellationToken), (Stage, Error)> {
    let session = inner
        .ensure_valid_session(false)
        .await
        .map_err(|e| (Stage::Session, e))?;
    open(inner, &patch.apply(session))
        .await
        .map_err(|e| (Stage::Transport, e))
}

async fn open(
    inner: &Arc<Inner>,
    session: &Session,
) -> Result<(Connection, tokio_util::sync::CancellationToken)> {
    let cfg = &inner.config;
    let ws = session.ws_url.trim();
    let tcp = session
        .tcp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let use_tcp = match cfg.socket.transport {
        TransportKind::WebSocket => false,
        TransportKind::Tcp => true,
        _ => ws.is_empty(),
    };
    let raw = if use_tcp { tcp.unwrap_or("") } else { ws };
    if raw.is_empty() {
        return Err(Error::Protocol(format!(
            "server returned no {} endpoint",
            if use_tcp { "tcp" } else { "websocket" }
        )));
    }
    let endpoint = Endpoint::parse(raw, cfg.use_ssl, cfg.allow_insecure)?;
    // A per-connection child token lets this connection's I/O end without ending the client.
    let child = inner.shutdown.child_token();
    let transport_token = child.clone();
    let link = timeout(cfg.socket.connect_timeout, async {
        if use_tcp {
            tcp::connect(&endpoint, session.token(), &inner.tracker, child).await
        } else {
            ws::connect(&endpoint, session.token(), true, &inner.tracker, child).await
        }
    })
    .await
    .map_err(|_| Error::Timeout(cfg.socket.connect_timeout))??;
    Ok((
        Connection::start(
            link,
            &cfg.socket,
            inner.events.clone(),
            &inner.tracker,
            &inner.shutdown,
        ),
        transport_token,
    ))
}

/// What a recovery step decided.
enum Next {
    /// Try to connect again right away (something changed).
    RetryNow,
    /// Back off as usual.
    Backoff,
    /// Give up with this error.
    Fatal(Error),
}

/// Force one re-authentication. Its own auth failure is fatal (the credentials are wrong).
async fn force_renew(inner: &Arc<Inner>) -> Next {
    match inner.ensure_valid_session(true).await {
        Ok(_) => Next::RetryNow,
        Err(e) if is_fatal(&e) => Next::Fatal(e),
        Err(e) => {
            tracing::warn!(error = %e, "re-authentication failed");
            Next::Backoff
        }
    }
}

/// Ask the gateway for a healthy endpoint (TS `_resolveHealthyEndpoint`).
async fn ask_healthy(inner: &Arc<Inner>, http: &Http, patch: &mut Patch) -> Next {
    let Ok(base) = inner.ensure_valid_session(false).await else {
        return Next::Backoff;
    };
    let current = patch.apply(Arc::clone(&base));
    match http
        .healthy_endpoint(&inner.config.login, current.gateway_credential())
        .await
    {
        Healthy::Endpoint(update) => {
            let changed = update.changes(&current);
            patch.0 = Some((base, Arc::new(current.with_endpoints(&update))));
            if changed {
                tracing::info!("gateway named a new endpoint; reconnecting");
                Next::RetryNow
            } else {
                Next::Backoff
            }
        }
        Healthy::Unauthorized => force_renew(inner).await,
        Healthy::Unavailable => Next::Backoff,
    }
}

#[allow(clippy::too_many_lines)] // one state machine reads best in one place
pub(crate) async fn run(inner: Arc<Inner>, state: watch::Sender<ConnectionState>) {
    let cfg = inner.config.socket.clone();
    let new_backoff = || {
        ExponentialBuilder::default()
            .with_min_delay(cfg.reconnect_min_delay)
            .with_max_delay(cfg.reconnect_max_delay)
            .with_jitter()
            .without_max_times()
            .build()
    };
    let http = match Http::new(&inner.config) {
        Ok(h) => Some(h),
        Err(e) => {
            tracing::warn!(error = %e, "healthy-endpoint fallback disabled");
            None
        }
    };
    let mut throttle = HealthyThrottle::default();
    let mut patch = Patch::default();
    let mut backoff = new_backoff();
    let mut attempt: u32 = 0;
    let mut connected_before = false;
    // One forced re-authentication per failure streak (reset by a healthy connection).
    let mut renewed = false;

    'run: loop {
        if inner.shutdown.is_cancelled() {
            break;
        }
        state.send_replace(ConnectionState::Connecting);
        let result = tokio::select! {
            () = inner.shutdown.cancelled() => break,
            r = connect_once(&inner, &patch) => r,
        };
        let next = match result {
            Ok((conn, transport)) => {
                let up_since = Instant::now();
                inner.conn.store(Some(Arc::new(conn.clone())));
                state.send_replace(ConnectionState::Connected);
                let _ = inner.events.send(Event::Connected {
                    reconnect: connected_before,
                });
                connected_before = true;
                tokio::select! {
                    () = inner.shutdown.cancelled() => { conn.close(); break; }
                    () = conn.closed() => {}
                }
                transport.cancel();
                inner.conn.store(None);
                tracing::info!("connection lost");
                // Only a connection that stayed up for a heartbeat period counts as healthy: a server that
                // accepts the transport and then drops us (bad token) must keep growing the backoff.
                if up_since.elapsed() >= cfg.heartbeat_interval {
                    attempt = 0;
                    backoff = new_backoff();
                    renewed = false;
                    Next::Backoff
                } else if renewed {
                    Next::Backoff
                } else {
                    // Dropped right away: most likely the token was refused. Renew once, then back off.
                    renewed = true;
                    match force_renew(&inner).await {
                        Next::Fatal(e) => Next::Fatal(e),
                        _ => Next::Backoff,
                    }
                }
            }
            Err((Stage::Transport, e)) if e.kind() == ErrorKind::Auth && !renewed => {
                tracing::warn!(error = %e, "connection refused the session; re-authenticating once");
                renewed = true;
                force_renew(&inner).await
            }
            Err((_, e)) if is_fatal(&e) => Next::Fatal(e),
            // Before the first connection, a refusal that retrying cannot fix (a 4xx answer such as
            // the gateway's 400 for a wrong api key, or a body we cannot parse) is returned by
            // `Client::connect` instead of being retried forever.
            Err((failed_at, e))
                if !connected_before
                    && !matches!(failed_at, Stage::Transport)
                    && !e.is_retryable() =>
            {
                Next::Fatal(e)
            }
            Err((_, e)) => {
                tracing::warn!(error = %e, "connect failed");
                match &http {
                    Some(http) if throttle.try_acquire(Instant::now()) => {
                        ask_healthy(&inner, http, &mut patch).await
                    }
                    _ => Next::Backoff,
                }
            }
        };
        match next {
            Next::Fatal(e) => {
                tracing::error!(error = %e, "fatal connection error; giving up");
                inner.set_fatal(e);
                break 'run;
            }
            Next::RetryNow => continue 'run,
            Next::Backoff => {}
        }
        attempt += 1;
        if cfg.reconnect_max_attempts.is_some_and(|max| attempt > max) {
            inner.set_fatal(Error::Network {
                context: "reconnect",
                source: "maximum reconnect attempts exceeded".into(),
            });
            break;
        }
        let delay = backoff.next().unwrap_or(cfg.reconnect_max_delay);
        state.send_replace(ConnectionState::Backoff { attempt });
        let _ = inner.events.send(Event::Reconnecting { attempt, delay });
        tokio::select! {
            () = inner.shutdown.cancelled() => break,
            () = sleep(delay) => {}
        }
    }
    inner.conn.store(None);
    state.send_replace(ConnectionState::Closed);
    let _ = inner.events.send(Event::Closed);
}
