//! The client handle: session management, the realtime connection and its lifecycle.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arc_swap::ArcSwapOption;
use bytes::Bytes;
use mezon_protocol::rtapi::Envelope;
use tokio::sync::{Mutex as AsyncMutex, broadcast, watch};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::agent::{
    AgentEvent, AgentSseConfig, AgentSseManager, MeetToken, MeetTokenRequest, PlayMediaRequest,
};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::event::{Event, Events};
use crate::http::Http;
use crate::session::Session;
use crate::socket::connection::Connection;
use crate::supervisor::{self, ConnectionState};

/// Seconds before expiry at which the session is renewed (matches the TypeScript SDK).
pub const SESSION_RENEW_BUFFER_SECS: i64 = 30;
/// How long [`Client::shutdown`] waits for background tasks.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(crate) struct Inner {
    pub(crate) config: Config,
    http: Http,
    session: ArcSwapOption<Session>,
    /// Serialises re-authentication so concurrent callers share one round trip.
    renew: AsyncMutex<()>,
    pub(crate) events: broadcast::Sender<Event>,
    pub(crate) tracker: TaskTracker,
    pub(crate) shutdown: CancellationToken,
    pub(crate) conn: ArcSwapOption<Connection>,
    state: watch::Sender<ConnectionState>,
    started: Mutex<bool>,
    fatal: Mutex<Option<Error>>,
    agent: Mutex<Option<Arc<AgentSseManager>>>,
    media: reqwest::Client,
    pub(crate) joined: Mutex<crate::ops::Joined>,
    #[cfg(feature = "token")]
    token: tokio::sync::OnceCell<mezon_mmn::TokenSender>,
}

impl Inner {
    pub(crate) fn set_fatal(&self, e: Error) {
        *self.fatal.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
    }

    fn take_fatal(&self) -> Option<Error> {
        self.fatal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    async fn authenticate(&self) -> Result<Arc<Session>> {
        let s = Arc::new(self.http.authenticate(&self.config).await?);
        self.session.store(Some(Arc::clone(&s)));
        tracing::debug!(user_id = %s.user_id, "authenticated");
        Ok(s)
    }

    pub(crate) async fn ensure_valid_session(&self, force: bool) -> Result<Arc<Session>> {
        let fresh = |s: &Option<Arc<Session>>| {
            s.as_ref()
                .is_some_and(|s| !s.is_expired(SESSION_RENEW_BUFFER_SECS))
        };
        if !force {
            let cur = self.session.load_full();
            if fresh(&cur) {
                return cur.ok_or(Error::Closed);
            }
        }
        let before = self.session.load_full();
        let _guard = self.renew.lock().await;
        // Someone else renewed while we waited: reuse their result.
        let now = self.session.load_full();
        let changed = match (&before, &now) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, Some(_)) => true,
            _ => false,
        };
        if changed && fresh(&now) {
            return now.ok_or(Error::Closed);
        }
        self.authenticate().await
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Cannot await here: cancel so tasks stop; `Client::shutdown` is the graceful path.
        self.shutdown.cancel();
    }
}

/// A cheap-to-clone handle to a Mezon client.
#[derive(Debug, Clone)]
pub struct Client {
    inner: Arc<Inner>,
    /// Cancels the background tasks when the last user-held handle is dropped (internal tasks hold
    /// `Inner` directly, so they do not keep the client alive).
    _guard: Option<Arc<tokio_util::sync::DropGuard>>,
}

impl Client {
    /// Create a client. No I/O happens here.
    ///
    /// # Errors
    /// Returns an error if the HTTP stack cannot be initialised.
    pub fn new(config: Config) -> Result<Self> {
        let http = Http::new(&config)?;
        let (config_timeout, config_ua) = (config.request_timeout, config.user_agent.clone());
        let (events, _) = broadcast::channel(config.socket.event_capacity);
        let (state, _) = watch::channel(ConnectionState::Idle);
        let inner = Arc::new(Inner {
            config,
            http,
            session: ArcSwapOption::empty(),
            renew: AsyncMutex::new(()),
            events,
            tracker: TaskTracker::new(),
            shutdown: CancellationToken::new(),
            conn: ArcSwapOption::empty(),
            state,
            started: Mutex::new(false),
            fatal: Mutex::new(None),
            agent: Mutex::new(None),
            joined: Mutex::default(),
            #[cfg(feature = "token")]
            token: tokio::sync::OnceCell::new(),
            media: reqwest::Client::builder()
                .timeout(config_timeout)
                .user_agent(config_ua)
                .build()
                .map_err(|e| Error::network("http client", e))?,
        });
        let guard = Arc::new(inner.shutdown.clone().drop_guard());
        Ok(Self {
            inner,
            _guard: Some(guard),
        })
    }

    pub(crate) fn inner_joined(&self) -> &Mutex<crate::ops::Joined> {
        &self.inner.joined
    }

    #[cfg(feature = "token")]
    pub(crate) fn token_cell(&self) -> &tokio::sync::OnceCell<mezon_mmn::TokenSender> {
        &self.inner.token
    }

    /// The configuration this client was built with.
    #[must_use]
    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    /// The current session, if authenticated.
    #[must_use]
    pub fn session(&self) -> Option<Arc<Session>> {
        self.inner.session.load_full()
    }

    /// Authenticate with the bot credentials and store the new session.
    ///
    /// # Errors
    /// Authentication, network, timeout or protocol errors.
    pub async fn authenticate(&self) -> Result<Arc<Session>> {
        self.inner.authenticate().await
    }

    /// Return a session valid for at least [`SESSION_RENEW_BUFFER_SECS`], re-authenticating at most
    /// once across concurrent callers. `force` always re-authenticates.
    ///
    /// # Errors
    /// Same as [`Client::authenticate`].
    pub async fn ensure_valid_session(&self, force: bool) -> Result<Arc<Session>> {
        self.inner.ensure_valid_session(force).await
    }

    /// A new independent event stream. Events published before this call are not replayed.
    #[must_use]
    pub fn events(&self) -> Events {
        Events::new(self.inner.events.subscribe())
    }

    /// Run `handler` for every event on a task owned by the client (stopped by [`Client::shutdown`]).
    ///
    /// Events are handled one at a time, in order. A panicking handler is caught and logged, and later
    /// events are still delivered; a slow handler makes the subscriber lag ([`Event::Lagged`]).
    ///
    /// ```no_run
    /// # async fn demo(client: mezon_sdk::Client) {
    /// client.on_event(|event| async move {
    ///     if let mezon_sdk::Event::ChannelMessage(m) = event {
    ///         println!("{}", m.content);
    ///     }
    /// });
    /// # }
    /// ```
    pub fn on_event<F, Fut>(&self, handler: F)
    where
        F: Fn(Event) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        use futures_util::FutureExt as _;
        let mut events = self.events();
        let stop = self.inner.shutdown.clone();
        self.inner.tracker.spawn(async move {
            loop {
                let event = tokio::select! {
                    () = stop.cancelled() => break,
                    ev = events.next() => match ev { Some(e) => e, None => break },
                };
                if std::panic::AssertUnwindSafe(handler(event))
                    .catch_unwind()
                    .await
                    .is_err()
                {
                    tracing::error!("event handler panicked; continuing");
                }
            }
        });
    }

    /// Start receiving AI-agent events ([`Event::Agent`]) from the server-sent-event stream. Idempotent.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] when the configured agent URL is not valid.
    pub fn connect_ai_agent_sse(&self) -> Result<()> {
        let manager = {
            let mut slot = self
                .inner
                .agent
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(m) = slot.as_ref() {
                Arc::clone(m)
            } else {
                let cfg = &self.inner.config;
                let base = url::Url::parse(&cfg.agent_event_url)
                    .map_err(|e| Error::InvalidInput(format!("agent_event_url: {e}")))?;
                let mut sse =
                    AgentSseConfig::new(base, cfg.client_id.get().to_string(), cfg.api_key.clone());
                sse.user_agent = Some(cfg.user_agent.clone());
                let (tx, mut rx) = broadcast::channel::<AgentEvent>(cfg.socket.event_capacity);
                let manager = Arc::new(AgentSseManager::new(sse, tx)?);
                let (events, stop) = (self.inner.events.clone(), self.inner.shutdown.clone());
                self.inner.tracker.spawn(async move {
                    loop {
                        tokio::select! {
                            () = stop.cancelled() => break,
                            r = rx.recv() => match r {
                                Ok(ev) => { let _ = events.send(Event::Agent(ev)); }
                                Err(broadcast::error::RecvError::Lagged(_)) => {}
                                Err(broadcast::error::RecvError::Closed) => break,
                            },
                        }
                    }
                });
                *slot = Some(Arc::clone(&manager));
                manager
            }
        };
        manager.connect()
    }

    /// Stop the AI-agent event stream (a later [`Client::connect_ai_agent_sse`] starts it again).
    pub async fn disconnect_ai_agent_sse(&self) {
        let manager = self
            .inner
            .agent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(m) = manager {
            m.stop().await;
        }
    }

    /// Request a `LiveKit` meeting token for a voice channel (over the socket, `GenerateMeetToken`).
    ///
    /// # Errors
    /// Socket errors, or [`Error::Protocol`] when the answer holds no token.
    pub async fn generate_meet_token(&self, request: &MeetTokenRequest) -> Result<MeetToken> {
        let body = self
            .api_request(
                crate::agent::GENERATE_MEET_TOKEN_API_NAME,
                Bytes::from(request.encode()),
                None,
            )
            .await?;
        MeetToken::decode(&body)
    }

    /// Ask the media server to play `request.url` in a voice room. Returns the server's JSON answer.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] without a room name, [`Error::Http`] on a non-2xx answer.
    pub async fn play_media(&self, request: &PlayMediaRequest) -> Result<serde_json::Value> {
        let session = self.ensure_valid_session(false).await?;
        let url = url::Url::parse(&self.inner.config.media_api_url)
            .map_err(|e| Error::InvalidInput(format!("media_api_url: {e}")))?;
        crate::agent::play_media(&self.inner.media, &url, session.token(), request).await
    }

    /// Observe the connection state.
    #[must_use]
    pub fn connection_state(&self) -> watch::Receiver<ConnectionState> {
        self.inner.state.subscribe()
    }

    /// Authenticate, open the realtime connection and start the supervisor that keeps it alive
    /// (automatic reconnect with backoff). Returns once the first connection is established.
    ///
    /// Calling it again while the client runs just waits for the connected state.
    ///
    /// # Errors
    /// A fatal error (bad credentials, invalid configuration), or [`Error::Closed`] if the client
    /// was shut down first.
    pub async fn connect(&self) -> Result<()> {
        let start = {
            let mut started = self
                .inner
                .started
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            !std::mem::replace(&mut *started, true)
        };
        let mut rx = self.inner.state.subscribe();
        if start {
            let inner = Arc::clone(&self.inner);
            let state = self.inner.state.clone();
            self.inner.tracker.spawn(supervisor::run(inner, state));
            self.spawn_rejoin();
        }
        let reached = rx
            .wait_for(|s| matches!(s, ConnectionState::Connected | ConnectionState::Closed))
            .await
            .map(|s| *s);
        match reached {
            Ok(ConnectionState::Connected) => Ok(()),
            _ => Err(self.inner.take_fatal().unwrap_or(Error::Closed)),
        }
    }

    /// After a reconnect the server has forgotten our joins: replay them (clans first).
    fn spawn_rejoin(&self) {
        let weak = Arc::downgrade(&self.inner);
        let mut events = self.events();
        let stop = self.inner.shutdown.clone();
        self.inner.tracker.spawn(async move {
            loop {
                let ev = tokio::select! {
                    () = stop.cancelled() => break,
                    ev = events.next() => match ev { Some(e) => e, None => break },
                };
                if !matches!(ev, Event::Connected { reconnect: true }) {
                    continue;
                }
                let Some(inner) = weak.upgrade() else { break };
                let client = Client {
                    inner,
                    _guard: None,
                };
                client.replay_joins().await;
            }
        });
    }

    fn connection(&self) -> Result<Arc<Connection>> {
        self.inner.conn.load_full().ok_or(Error::Disconnected)
    }

    /// Send a raw realtime envelope and wait for the response carrying the same correlation id.
    /// This is the escape hatch for operations without a typed helper.
    ///
    /// # Errors
    /// [`Error::Disconnected`] when not connected, [`Error::Timeout`], or a server error.
    pub async fn request_envelope(
        &self,
        envelope: Envelope,
        deadline: Option<Duration>,
    ) -> Result<Envelope> {
        self.connection()?.request(envelope, deadline).await
    }

    pub(crate) async fn send_envelope(&self, envelope: Envelope) -> Result<()> {
        self.connection()?.send(envelope).await
    }

    /// Call an RPC by name (e.g. `"ListClanDescs"`) over the socket with an encoded protobuf body and
    /// return the encoded protobuf response.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for an unknown name, plus the errors of [`Client::request_envelope`].
    pub async fn api_request(
        &self,
        name: &str,
        body: Bytes,
        deadline: Option<Duration>,
    ) -> Result<Bytes> {
        self.connection()?.api_request(name, body, deadline).await
    }

    /// Stop reconnecting, close the connection and wait (up to 5 s) for every background task.
    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.inner.tracker.close();
        if timeout(SHUTDOWN_GRACE, self.inner.tracker.wait())
            .await
            .is_err()
        {
            tracing::warn!("background tasks did not stop within the shutdown grace period");
        }
    }
}
