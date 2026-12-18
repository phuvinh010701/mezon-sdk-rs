//! Bounded fetch-through caches for clans, channels and users, kept in sync from realtime events.
//!
//! [`Cache`] is owned by the application (the [`Client`] does not hold it, so there is no reference
//! cycle). Lookups that miss call the matching RPC once even under concurrent callers (single-flight);
//! entries are evicted least-recently-used beyond [`CacheConfig::capacity`] and, optionally, after
//! [`CacheConfig::ttl`]. [`Cache::apply_event`] applies one event; [`Cache::spawn_event_sync`] runs a
//! background task that does it for every event until [`Cache::close`].
//!
//! Hand-written instead of `moka` (researched 2026-12-18, 0.12.16, MSRV 1.71.1): the `future` feature
//! adds ~15 transitive crates (crossbeam, `parking_lot`, async-lock, event-listener, uuid, futures-util
//! with proc-macros) for three small maps, and we need "an event received during a fetch wins over the
//! fetch result", which moka's `try_get_with` does not offer.
//!
//! ```no_run
//! use mezon_sdk::{ChannelId, Client, Config};
//! use mezon_sdk::cache::{Cache, CacheConfig};
//! use std::time::Duration;
//!
//! # async fn demo(client: Client) -> mezon_sdk::Result<()> {
//! client.connect().await?;
//! let cache = Cache::with_config(client.clone(), CacheConfig::default().ttl(Duration::from_secs(600)));
//! cache.spawn_event_sync()?;
//! if let Some(channel) = cache.get_channel(ChannelId(42)).await? {
//!     println!("{}", channel.name());
//! }
//! cache.close().await;
//! # Ok(()) }
//! ```

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use mezon_protocol::api::ChannelMessage;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::event::Event;
use crate::id::{ChannelId, ClanId, MessageId, UserId};
use crate::message::{MessageCode, OutgoingMessage};
use crate::rpc::ChannelQuery;
use crate::store::MessageStore;
use crate::structures::{Channel, Clan, Message, User};

/// Default per-map capacity.
pub const DEFAULT_CAPACITY: usize = 10_000;

/// Default number of messages kept per channel (TS `TextChannel.messages` holds 200).
pub const DEFAULT_MESSAGES_PER_CHANNEL: usize = 200;

/// Queue length between the cache and an attached [`MessageStore`]; messages beyond it are dropped
/// (with a warning) rather than slowing event delivery.
const STORE_QUEUE: usize = 1024;

/// Capacity and expiry of each map in a [`Cache`].
///
/// ```
/// use mezon_sdk::cache::CacheConfig;
/// use std::time::Duration;
///
/// let cfg = CacheConfig::default().capacity(500).ttl(Duration::from_secs(60));
/// assert_eq!((cfg.capacity, cfg.ttl), (500, Some(Duration::from_secs(60))));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[must_use]
pub struct CacheConfig {
    /// Maximum entries per map (clans, channels, users); least recently used entries go first.
    pub capacity: usize,
    /// Entry lifetime; `None` (default) keeps entries until evicted, invalidated or changed by events.
    pub ttl: Option<Duration>,
    /// Messages kept per channel (least recently used first out); channels with cached messages are
    /// bounded by `capacity`. `0` disables the message cache.
    pub messages_per_channel: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_CAPACITY,
            ttl: None,
            messages_per_channel: DEFAULT_MESSAGES_PER_CHANNEL,
        }
    }
}

impl CacheConfig {
    /// Sets the per-map capacity.
    pub fn capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity;
        self
    }

    /// Sets the entry lifetime.
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl = Some(ttl);
        self
    }

    /// Sets how many messages are kept per channel (`0` disables the message cache).
    pub fn messages_per_channel(mut self, n: usize) -> Self {
        self.messages_per_channel = n;
        self
    }
}

/// A copy of `e` for the callers that shared a fetch (the leader keeps the original).
fn share_error(e: &Error) -> Error {
    match e {
        Error::InvalidInput(s) => Error::InvalidInput(s.clone()),
        Error::Auth(s) => Error::Auth(s.clone()),
        Error::Http {
            status,
            body_snippet,
        } => Error::Http {
            status: *status,
            body_snippet: body_snippet.clone(),
        },
        Error::Network { context, source } => Error::Network {
            context,
            source: Box::new(std::io::Error::other(source.to_string())),
        },
        Error::Timeout(d) => Error::Timeout(*d),
        Error::Disconnected => Error::Disconnected,
        Error::Server { code, message } => Error::Server {
            code: *code,
            message: message.clone(),
        },
        Error::Protocol(s) => Error::Protocol(s.clone()),
        Error::RateLimited { retry_after } => Error::RateLimited {
            retry_after: *retry_after,
        },
        Error::Closed => Error::Closed,
        other => Error::Protocol(format!("shared fetch failed: {other}")),
    }
}

type Outcome<V> = Option<Result<Option<V>>>;

struct Slot<V> {
    value: V,
    tick: u64,
    expires: Option<Instant>,
}

struct Flight<V> {
    id: u64,
    rx: watch::Receiver<Outcome<V>>,
}

struct State<K, V> {
    entries: HashMap<K, Slot<V>>,
    order: BTreeMap<u64, K>,
    flights: HashMap<K, Flight<V>>,
    tick: u64,
    next_flight: u64,
}

/// One bounded LRU/TTL map with single-flight fetches.
pub(crate) struct Store<K, V> {
    state: Mutex<State<K, V>>,
    config: CacheConfig,
}

impl<K, V> fmt::Debug for Store<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("Store")
            .field("len", &st.entries.len())
            .field("in_flight", &st.flights.len())
            .field("config", &self.config)
            .finish()
    }
}

enum Role<V> {
    Leader(watch::Sender<Outcome<V>>, u64),
    Follower(watch::Receiver<Outcome<V>>),
}

/// Removes an abandoned flight (leader future dropped) so the next caller fetches again.
struct FlightGuard<'a, K: Eq + Hash, V> {
    store: &'a Store<K, V>,
    key: &'a K,
    id: u64,
}

impl<K: Eq + Hash, V> Drop for FlightGuard<'_, K, V> {
    fn drop(&mut self) {
        let mut st = self.store.lock();
        if st.flights.get(self.key).is_some_and(|f| f.id == self.id) {
            st.flights.remove(self.key);
        }
    }
}

impl<K, V> Store<K, V> {
    fn lock(&self) -> MutexGuard<'_, State<K, V>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<K: Eq + Hash + Clone, V: Clone> Store<K, V> {
    pub(crate) fn new(config: CacheConfig) -> Self {
        Self {
            state: Mutex::new(State {
                entries: HashMap::new(),
                order: BTreeMap::new(),
                flights: HashMap::new(),
                tick: 0,
                next_flight: 0,
            }),
            config,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.lock().entries.len()
    }

    fn get_locked(st: &mut State<K, V>, key: &K) -> Option<V> {
        let now = Instant::now();
        let expired = st
            .entries
            .get(key)
            .is_some_and(|s| s.expires.is_some_and(|e| e <= now));
        if expired {
            if let Some(slot) = st.entries.remove(key) {
                st.order.remove(&slot.tick);
            }
            return None;
        }
        st.tick += 1;
        let tick = st.tick;
        let slot = st.entries.get_mut(key)?;
        let old = std::mem::replace(&mut slot.tick, tick);
        let value = slot.value.clone();
        st.order.remove(&old);
        st.order.insert(tick, key.clone());
        Some(value)
    }

    fn insert_locked(&self, st: &mut State<K, V>, key: K, value: V) {
        st.tick += 1;
        let tick = st.tick;
        let expires = self.config.ttl.map(|t| Instant::now() + t);
        if let Some(old) = st.entries.insert(
            key.clone(),
            Slot {
                value,
                tick,
                expires,
            },
        ) {
            st.order.remove(&old.tick);
        }
        st.order.insert(tick, key);
        while st.entries.len() > self.config.capacity {
            let Some((_, k)) = st.order.pop_first() else {
                break;
            };
            st.entries.remove(&k);
        }
    }

    /// A cached, unexpired value (marks it recently used).
    pub(crate) fn get(&self, key: &K) -> Option<V> {
        Self::get_locked(&mut self.lock(), key)
    }

    /// Insert or replace; an in-flight fetch for the key will not overwrite it.
    pub(crate) fn insert(&self, key: K, value: V) {
        let mut st = self.lock();
        st.flights.remove(&key);
        self.insert_locked(&mut st, key, value);
    }

    /// Modify a cached value in place; returns whether it was cached. Always supersedes an in-flight fetch.
    pub(crate) fn update(&self, key: &K, f: impl FnOnce(&mut V)) -> bool {
        let mut st = self.lock();
        st.flights.remove(key);
        match st.entries.get_mut(key) {
            Some(slot) => {
                f(&mut slot.value);
                true
            }
            None => false,
        }
    }

    /// Insert, or merge into the cached value.
    pub(crate) fn upsert(&self, key: K, value: V, merge: impl FnOnce(&mut V, V)) {
        let mut st = self.lock();
        st.flights.remove(&key);
        if Self::get_locked(&mut st, &key).is_some() {
            if let Some(slot) = st.entries.get_mut(&key) {
                merge(&mut slot.value, value);
            }
        } else {
            self.insert_locked(&mut st, key, value);
        }
    }

    pub(crate) fn remove(&self, key: &K) -> Option<V> {
        let mut st = self.lock();
        st.flights.remove(key);
        let slot = st.entries.remove(key)?;
        st.order.remove(&slot.tick);
        Some(slot.value)
    }

    pub(crate) fn retain(&self, mut keep: impl FnMut(&V) -> bool) {
        let mut st = self.lock();
        let gone: Vec<(K, u64)> = st
            .entries
            .iter()
            .filter(|(_, s)| !keep(&s.value))
            .map(|(k, s)| (k.clone(), s.tick))
            .collect();
        for (k, tick) in gone {
            st.entries.remove(&k);
            st.order.remove(&tick);
            st.flights.remove(&k);
        }
    }

    /// Unexpired values whose key matches (does not touch recency).
    pub(crate) fn values_where(&self, mut keep: impl FnMut(&K) -> bool) -> Vec<V> {
        let now = Instant::now();
        self.lock()
            .entries
            .iter()
            .filter(|(k, s)| keep(k) && s.expires.is_none_or(|e| e > now))
            .map(|(_, s)| s.value.clone())
            .collect()
    }

    pub(crate) fn clear(&self) {
        let mut st = self.lock();
        st.entries.clear();
        st.order.clear();
        st.flights.clear();
    }

    /// The cached value, or the result of `fetch`, run at most once at a time per key. `Ok(None)` and
    /// errors are not cached; waiters receive a copy of the leader's error.
    pub(crate) async fn get_or_fetch<F, Fut>(&self, key: &K, fetch: F) -> Result<Option<V>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Option<V>>>,
    {
        let mut fetch = Some(fetch);
        loop {
            let role = {
                let mut st = self.lock();
                if let Some(v) = Self::get_locked(&mut st, key) {
                    return Ok(Some(v));
                }
                if let Some(f) = st.flights.get(key) {
                    Role::Follower(f.rx.clone())
                } else {
                    let (tx, rx) = watch::channel(None);
                    st.next_flight += 1;
                    let id = st.next_flight;
                    st.flights.insert(key.clone(), Flight { id, rx });
                    Role::Leader(tx, id)
                }
            };
            match role {
                Role::Follower(mut rx) => {
                    if let Ok(done) = rx.wait_for(Option::is_some).await {
                        return match &*done {
                            Some(Ok(v)) => Ok(v.clone()),
                            Some(Err(e)) => Err(share_error(e)),
                            None => Ok(None),
                        };
                    }
                    // The leader was cancelled: try again (possibly as the new leader).
                }
                Role::Leader(tx, id) => {
                    let Some(fetch) = fetch.take() else {
                        return Ok(None);
                    };
                    let _guard = FlightGuard {
                        store: self,
                        key,
                        id,
                    };
                    let out = fetch().await;
                    {
                        let mut st = self.lock();
                        // Still ours: nothing invalidated or wrote the key meanwhile, so the result is current.
                        if st.flights.get(key).is_some_and(|f| f.id == id) {
                            st.flights.remove(key);
                            if let Ok(Some(v)) = &out {
                                self.insert_locked(&mut st, key.clone(), v.clone());
                            }
                        }
                    }
                    let shared = match &out {
                        Ok(v) => Ok(v.clone()),
                        Err(e) => Err(share_error(e)),
                    };
                    tx.send_replace(Some(shared));
                    return out;
                }
            }
        }
    }
}

type ChannelMessages = Arc<Store<MessageId, Message>>;

/// A write for the attached [`MessageStore`].
#[derive(Debug)]
enum StoreOp {
    Save(Arc<ChannelMessage>),
    Remove(ChannelId, MessageId),
}

#[derive(Debug, Clone)]
struct Sink {
    store: Arc<dyn MessageStore>,
    tx: mpsc::Sender<StoreOp>,
}

#[derive(Debug)]
struct Shared {
    client: Client,
    config: CacheConfig,
    clans: Store<ClanId, Clan>,
    channels: Store<ChannelId, Channel>,
    users: Store<UserId, User>,
    messages: Store<ChannelId, ChannelMessages>,
    loaded_clans: Mutex<HashSet<ClanId>>,
    sink: Mutex<Option<Sink>>,
    tracker: TaskTracker,
    cancel: CancellationToken,
    syncing: AtomicBool,
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Fetch-through caches of [`Clan`], [`Channel`] and [`User`] values for one [`Client`].
///
/// Cheap to clone (clones share the maps). The background sync task started by
/// [`Cache::spawn_event_sync`] is owned by the cache's own `TaskTracker`: stop it with
/// [`Cache::close`] (it also stops when the last clone is dropped, or when the client reports
/// [`Event::Closed`]).
#[derive(Debug, Clone)]
pub struct Cache {
    inner: Arc<Shared>,
}

impl Cache {
    /// A cache with the default configuration.
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self::with_config(client, CacheConfig::default())
    }

    /// A cache with the given capacity and TTL.
    #[must_use]
    pub fn with_config(client: Client, config: CacheConfig) -> Self {
        Self {
            inner: Arc::new(Shared {
                client,
                config,
                clans: Store::new(config),
                channels: Store::new(config),
                users: Store::new(config),
                // Channel buckets never expire on their own; the messages inside follow `ttl`.
                messages: Store::new(CacheConfig {
                    ttl: None,
                    ..config
                }),
                loaded_clans: Mutex::new(HashSet::new()),
                sink: Mutex::new(None),
                tracker: TaskTracker::new(),
                cancel: CancellationToken::new(),
                syncing: AtomicBool::new(false),
            }),
        }
    }

    /// The client used for fetches.
    #[must_use]
    pub fn client(&self) -> &Client {
        &self.inner.client
    }

    fn self_id(&self) -> UserId {
        self.inner
            .client
            .session()
            .map_or(self.inner.client.config().client_id, |s| s.user_id)
    }

    /// A cached clan (no I/O).
    #[must_use]
    pub fn clan(&self, id: ClanId) -> Option<Clan> {
        self.inner.clans.get(&id)
    }

    /// A cached channel (no I/O).
    #[must_use]
    pub fn channel(&self, id: ChannelId) -> Option<Channel> {
        self.inner.channels.get(&id)
    }

    /// A cached user (no I/O).
    #[must_use]
    pub fn user(&self, id: UserId) -> Option<User> {
        self.inner.users.get(&id)
    }

    /// Number of cached (clans, channels, users), including expired entries not yet purged.
    #[must_use]
    pub fn len(&self) -> (usize, usize, usize) {
        (
            self.inner.clans.len(),
            self.inner.channels.len(),
            self.inner.users.len(),
        )
    }

    /// A clan, fetched with `ListClanDescs` on a miss (which also caches every other listed clan).
    /// `Ok(None)` when the bot is not in that clan.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn get_clan(&self, id: ClanId) -> Result<Option<Clan>> {
        let inner = &self.inner;
        inner
            .clans
            .get_or_fetch(&id, || async move {
                let mut found = None;
                for desc in inner.client.list_clans().await? {
                    let clan = Clan::from_desc(desc);
                    if clan.id() == id {
                        found = Some(clan);
                    } else if clan.id().get() != 0 {
                        inner.clans.insert(clan.id(), clan);
                    }
                }
                Ok(found)
            })
            .await
    }

    /// A channel, fetched with `ListChannelDetail` on a miss. `Ok(None)` when the server returns no channel.
    ///
    /// # Errors
    /// As [`Client::channel_detail`].
    pub async fn get_channel(&self, id: ChannelId) -> Result<Option<Channel>> {
        let client = &self.inner.client;
        self.inner
            .channels
            .get_or_fetch(&id, || async move {
                let desc = client.channel_detail(id).await?;
                Ok((desc.channel_id != 0).then(|| Channel::from_desc(desc)))
            })
            .await
    }

    /// A user. On a miss the bot's DM channels are listed (`ListChannelDescs`, type DM) and every DM
    /// peer is cached with its DM channel id. Never creates a DM (unlike the reference SDKs); use
    /// [`Cache::dm_user`] for that. `Ok(None)` for a user not seen yet.
    ///
    /// # Errors
    /// As [`Client::list_channels`].
    pub async fn get_user(&self, id: UserId) -> Result<Option<User>> {
        let this = self;
        self.inner
            .users
            .get_or_fetch(&id, || async move {
                let mut found = None;
                for user in this.list_dm_peers().await? {
                    if user.id == id {
                        found = Some(user);
                    } else {
                        this.upsert_user(user);
                    }
                }
                Ok(found)
            })
            .await
    }

    /// Lists the bot's one-to-one DM channels, caches them, and returns their peers (with
    /// `dm_channel_id` and the username the listing carries). TS `ChannelManager.initAllDmChannels`
    /// filter: a channel id, at least one user id and type DM.
    async fn list_dm_peers(&self) -> Result<Vec<User>> {
        let mut peers = Vec::new();
        for desc in self.inner.client.list_channels(ChannelQuery::dms()).await? {
            if desc.channel_id == 0 {
                continue;
            }
            let channel = Channel::from_desc(desc);
            let Some(peer) = channel.dm_peer() else {
                continue;
            };
            let mut user = User::new(peer);
            user.dm_channel_id = Some(channel.id());
            if let Some(label) = channel.desc().usernames.first() {
                user.username.clone_from(label);
            }
            self.inner.channels.upsert(channel.id(), channel, |_, _| {});
            peers.push(user);
        }
        Ok(peers)
    }

    /// Lists the bot's DM channels and caches every peer and channel (TS
    /// `ChannelManager.initAllDmChannels`). Returns the map from peer to DM channel
    /// (`getAllDmChannels`). Errors are returned (TS swallows them).
    ///
    /// ```no_run
    /// # async fn demo(cache: mezon_sdk::cache::Cache) -> mezon_sdk::Result<()> {
    /// let dms = cache.load_dm_channels().await?;
    /// println!("{} DM channels", dms.len());
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// As [`Client::list_channels`].
    pub async fn load_dm_channels(&self) -> Result<HashMap<UserId, ChannelId>> {
        let mut map = HashMap::new();
        for user in self.list_dm_peers().await? {
            if let Some(ch) = user.dm_channel_id {
                map.insert(user.id, ch);
            }
            self.upsert_user(user);
        }
        Ok(map)
    }

    /// A user with a DM channel: the cached/listed one, or a newly created (and joined) DM.
    ///
    /// # Errors
    /// As [`Cache::get_user`] and [`Client::create_dm_channel`].
    pub async fn dm_user(&self, id: UserId) -> Result<User> {
        let mut user = self.get_user(id).await?.unwrap_or_else(|| User::new(id));
        if user.dm_channel_id.is_none() {
            let desc = self.inner.client.create_dm_channel(id).await?;
            user.dm_channel_id = Some(ChannelId(desc.channel_id));
            self.inner
                .channels
                .insert(ChannelId(desc.channel_id), Channel::from_desc(desc));
        }
        self.upsert_user(user.clone());
        Ok(user)
    }

    /// The clan's text channels, listed and cached (always calls the server; see
    /// [`Cache::clan_channels`] for the load-once variant).
    ///
    /// # Errors
    /// As [`Client::list_channels`].
    pub async fn load_clan_channels(&self, clan: ClanId) -> Result<Vec<Channel>> {
        let query = ChannelQuery::clan(clan).channel_type(crate::message::ChannelType::Channel);
        let channels: Vec<Channel> = self
            .inner
            .client
            .list_channels(query)
            .await?
            .into_iter()
            .filter(|d| d.channel_id != 0)
            .map(Channel::from_desc)
            .collect();
        for c in &channels {
            self.inner.channels.insert(c.id(), c.clone());
        }
        self.loaded_clans().insert(clan);
        Ok(channels)
    }

    /// The clan's cached text channels, listing them from the server only the first time (TS
    /// `Clan.loadChannels`; reset by [`Cache::clear`], a reconnect or `Lagged`).
    ///
    /// # Errors
    /// As [`Cache::load_clan_channels`].
    pub async fn clan_channels(&self, clan: ClanId) -> Result<Vec<Channel>> {
        if self.loaded_clans().contains(&clan) {
            let text = crate::message::ChannelType::Channel.as_i32();
            return Ok(self
                .inner
                .channels
                .values_where(|_| true)
                .into_iter()
                .filter(|c| c.clan_id() == clan && c.desc().r#type == text)
                .collect());
        }
        self.load_clan_channels(clan).await
    }

    fn loaded_clans(&self) -> MutexGuard<'_, HashSet<ClanId>> {
        self.inner
            .loaded_clans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn sink(&self) -> Option<Sink> {
        self.inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn bucket(&self, channel: ChannelId) -> Option<ChannelMessages> {
        self.inner.messages.get(&channel)
    }

    fn bucket_or_create(&self, channel: ChannelId) -> ChannelMessages {
        if let Some(b) = self.bucket(channel) {
            return b;
        }
        let cfg = self.inner.config;
        let bucket = Arc::new(Store::new(cfg.capacity(cfg.messages_per_channel)));
        let mut out = Arc::clone(&bucket);
        self.inner
            .messages
            .upsert(channel, bucket, |cur, _| out = Arc::clone(cur));
        out
    }

    /// A cached message (no I/O).
    #[must_use]
    pub fn message(&self, channel: ChannelId, id: MessageId) -> Option<Message> {
        self.bucket(channel)?.get(&id)
    }

    /// The cached messages of a channel, newest first (no I/O).
    #[must_use]
    pub fn channel_messages(&self, channel: ChannelId) -> Vec<Message> {
        let mut all = self
            .bucket(channel)
            .map_or_else(Vec::new, |b| b.values_where(|_| true));
        all.sort_by_key(|m| std::cmp::Reverse(m.id()));
        all
    }

    /// A message: the cached one, else the attached [`MessageStore`]'s (then cached), else `None`
    /// (TS `TextChannel.messages.fetch`, which reads its SQLite database).
    ///
    /// # Errors
    /// As the store's [`MessageStore::get`].
    pub async fn fetch_message(
        &self,
        channel: ChannelId,
        id: MessageId,
    ) -> Result<Option<Message>> {
        if self.inner.config.messages_per_channel == 0 {
            return match self.sink() {
                Some(sink) => Ok(sink.store.get(channel, id).await?.map(Message::new)),
                None => Ok(None),
            };
        }
        let bucket = self.bucket_or_create(channel);
        let sink = self.sink();
        bucket
            .get_or_fetch(&id, || async move {
                match sink {
                    Some(sink) => Ok(sink.store.get(channel, id).await?.map(Message::new)),
                    None => Ok(None),
                }
            })
            .await
    }

    /// Caches a message (not persisted; see [`Cache::observe_message`]).
    pub fn insert_message(&self, message: Message) {
        if self.inner.config.messages_per_channel == 0 || message.id().get() == 0 {
            return;
        }
        let bucket = self.bucket_or_create(message.channel_id());
        bucket.upsert(message.id(), message, |cur, new| {
            *cur = new.fill_times_from(cur);
        });
    }

    /// Drops a cached message (and removes it from the attached store).
    pub fn invalidate_message(&self, channel: ChannelId, id: MessageId) {
        if let Some(b) = self.bucket(channel) {
            b.remove(&id);
        }
        self.persist(StoreOp::Remove(channel, id));
    }

    fn persist(&self, op: StoreOp) {
        let Some(sink) = self.sink() else { return };
        if let Err(mpsc::error::TrySendError::Full(_)) = sink.tx.try_send(op) {
            tracing::warn!(
                queue = STORE_QUEUE,
                "message store is behind; dropping a write"
            );
        }
    }

    /// Attaches a [`MessageStore`]: from now on every message the cache observes is written to it by a
    /// background task (owned by this cache, bounded queue, stopped by [`Cache::close`] after it
    /// drains), and [`Cache::fetch_message`] reads it on a miss. Replaces a previously attached store.
    /// Must be called inside a Tokio runtime.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use mezon_sdk::store::MemoryMessageStore;
    ///
    /// # fn demo(cache: mezon_sdk::cache::Cache) -> mezon_sdk::Result<()> {
    /// cache.attach_message_store(Arc::new(MemoryMessageStore::new(10_000)))?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::Closed`] after [`Cache::close`].
    pub fn attach_message_store(&self, store: Arc<dyn MessageStore>) -> Result<()> {
        if self.inner.cancel.is_cancelled() {
            return Err(Error::Closed);
        }
        let (tx, mut rx) = mpsc::channel::<StoreOp>(STORE_QUEUE);
        let writer = Arc::clone(&store);
        let cancel = self.inner.cancel.clone();
        self.inner.tracker.spawn(async move {
            let apply = |op: StoreOp| {
                let writer = Arc::clone(&writer);
                async move {
                    let r = match op {
                        StoreOp::Save(m) => writer.save(m).await,
                        StoreOp::Remove(c, id) => writer.remove(c, id).await,
                    };
                    if let Err(e) = r {
                        tracing::warn!(error = %e, "message store write failed");
                    }
                }
            };
            loop {
                let op = tokio::select! {
                    () = cancel.cancelled() => break,
                    op = rx.recv() => op,
                };
                match op {
                    Some(op) => apply(op).await,
                    None => return, // replaced by another store, or the cache was dropped
                }
            }
            // Closing: write what was already queued, then stop.
            rx.close();
            while let Some(op) = rx.recv().await {
                apply(op).await;
            }
        });
        *self
            .inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Sink { store, tx });
        Ok(())
    }

    /// Detaches the message store (queued writes still complete).
    pub fn detach_message_store(&self) {
        self.inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// Sends to a channel and caches (and persists) the returned message (TS `TextChannel.send`).
    ///
    /// ```no_run
    /// use mezon_sdk::ChannelId;
    /// use mezon_sdk::message::OutgoingMessage;
    ///
    /// # async fn demo(cache: mezon_sdk::cache::Cache) -> mezon_sdk::Result<()> {
    /// if let Some(channel) = cache.get_channel(ChannelId(2)).await? {
    ///     let sent = cache.send(&channel, &OutgoingMessage::text("working...")).await?;
    ///     cache.update_message(&sent, OutgoingMessage::text("done")).await?;
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// As [`Channel::send`].
    pub async fn send(&self, channel: &Channel, message: &OutgoingMessage) -> Result<Message> {
        let sent = channel.send(&self.inner.client, message).await?;
        self.record(&sent);
        Ok(sent)
    }

    /// Replies to a message and caches the reply (TS `Message.reply`).
    ///
    /// # Errors
    /// As [`Message::reply`].
    pub async fn reply(&self, to: &Message, message: OutgoingMessage) -> Result<Message> {
        let sent = to.reply(&self.inner.client, message).await?;
        self.record(&sent);
        Ok(sent)
    }

    /// Edits a message, filling its creation time from the cache when the value passed in does not
    /// carry it (TS `Message.update`), and caches the edited message.
    ///
    /// # Errors
    /// As [`Message::update`].
    pub async fn update_message(
        &self,
        original: &Message,
        message: OutgoingMessage,
    ) -> Result<Message> {
        let mut original = original.clone();
        if original.create_time_seconds() == 0 {
            if let Some(cached) = self.message(original.channel_id(), original.id()) {
                original = original.fill_times_from(&cached);
            } else if let Ok(Some(stored)) = self
                .fetch_message(original.channel_id(), original.id())
                .await
            {
                original = original.fill_times_from(&stored);
            }
        }
        let edited = original.update(&self.inner.client, message).await?;
        self.record(&edited);
        Ok(edited)
    }

    /// Deletes a message and drops it from the cache and the attached store.
    ///
    /// # Errors
    /// As [`Message::delete`].
    pub async fn delete_message(&self, message: &Message) -> Result<()> {
        message.delete(&self.inner.client).await?;
        self.invalidate_message(message.channel_id(), message.id());
        Ok(())
    }

    /// Sends a direct message to a user, creating the DM channel when needed, and caches the sent
    /// message (TS `User.sendDM` through `client.users.fetch`).
    ///
    /// # Errors
    /// As [`Cache::dm_user`] and [`Client::send_message`].
    pub async fn send_dm(&self, user: UserId, message: &OutgoingMessage) -> Result<Message> {
        let mut user = self.dm_user(user).await?;
        let sent = user.send_dm(&self.inner.client, message).await?;
        self.record(&sent);
        Ok(sent)
    }

    fn record(&self, message: &Message) {
        self.insert_message(message.clone());
        self.persist(StoreOp::Save(Arc::new(message.raw().clone())));
    }

    /// Caches a clan.
    pub fn insert_clan(&self, clan: Clan) {
        self.inner.clans.insert(clan.id(), clan);
    }

    /// Caches a channel.
    pub fn insert_channel(&self, channel: Channel) {
        self.inner.channels.insert(channel.id(), channel);
    }

    /// Caches a user, merging non-empty profile fields into a cached entry.
    pub fn upsert_user(&self, user: User) {
        self.inner
            .users
            .upsert(user.id, user, |cur, new| cur.merge(&new));
    }

    /// Drops a clan.
    pub fn invalidate_clan(&self, id: ClanId) {
        self.inner.clans.remove(&id);
    }

    /// Drops a channel.
    pub fn invalidate_channel(&self, id: ChannelId) {
        self.inner.channels.remove(&id);
    }

    /// Drops a user.
    pub fn invalidate_user(&self, id: UserId) {
        self.inner.users.remove(&id);
    }

    /// Drops everything, cached messages included (in-flight fetches will not repopulate). The
    /// attached store is not touched.
    pub fn clear(&self) {
        self.clear_entities();
        self.inner.messages.clear();
    }

    /// Drops clans, channels and users (state that events keep current); keeps message history.
    fn clear_entities(&self) {
        self.inner.clans.clear();
        self.inner.channels.clear();
        self.inner.users.clear();
        self.loaded_clans().clear();
    }

    /// Records a received message (TS `_initChannelMessageCache`): refreshes the sender's profile,
    /// caches the message per channel (an edit, code [`MessageCode::CHAT_UPDATE`], keeps the original
    /// creation time; a removal, [`MessageCode::CHAT_REMOVE`], drops it) and queues it for the attached
    /// [`MessageStore`].
    pub fn observe_message(&self, m: &ChannelMessage) {
        if m.sender_id != 0 {
            self.upsert_user(User::from_message(m));
        }
        // Ephemeral messages (and their edits and deletions) are private and transient: never history.
        let ephemeral = [
            MessageCode::EPHEMERAL,
            MessageCode::UPDATE_EPHEMERAL,
            MessageCode::DELETE_EPHEMERAL,
        ]
        .contains(&MessageCode(m.code));
        if ephemeral || m.message_id == 0 || m.channel_id == 0 {
            return;
        }
        let (channel, id) = (ChannelId(m.channel_id), MessageId(m.message_id));
        if MessageCode(m.code) == MessageCode::CHAT_REMOVE {
            self.invalidate_message(channel, id);
            return;
        }
        let message = Message::new(m.clone());
        let message = match self.message(channel, id) {
            Some(cached) => message.fill_times_from(&cached),
            None => message,
        };
        self.insert_message(message.clone());
        self.persist(StoreOp::Save(Arc::new(message.raw().clone())));
    }

    /// Applies one event:
    ///
    /// - `ChannelCreatedEvent` caches the channel; `ChannelUpdatedEvent` updates it in place (or drops a
    ///   pending fetch); `ChannelDeletedEvent` drops it.
    /// - `UserChannelAddedEvent` caches the channel description and the listed users;
    ///   `UserChannelRemovedEvent` drops the channel when the bot was removed.
    /// - `UserClanRemovedEvent` for the bot drops the clan and its channels.
    /// - `UserProfileUpdatedEvent` / `ClanUpdatedEvent` update cached entries; `ChannelMessage` refreshes
    ///   the sender's profile.
    /// - `ChannelMessage` is recorded with [`Cache::observe_message`].
    /// - `Lagged` and `Connected { reconnect: true }` clear clans, channels and users (events may have
    ///   been missed); message history is kept.
    ///
    /// ```no_run
    /// # fn demo(client: mezon_sdk::Client, event: mezon_sdk::Event) {
    /// let cache = mezon_sdk::cache::Cache::new(client);
    /// cache.apply_event(&event);
    /// # }
    /// ```
    pub fn apply_event(&self, event: &Event) {
        let s = &self.inner;
        match event {
            Event::ChannelCreatedEvent(e) if e.channel_id != 0 => {
                s.channels
                    .insert(ChannelId(e.channel_id), Channel::from_created(e));
            }
            Event::ChannelUpdatedEvent(e) if !e.is_error => {
                s.channels
                    .update(&ChannelId(e.channel_id), |c| c.apply_update(e));
            }
            Event::ChannelDeletedEvent(e) => {
                s.channels.remove(&ChannelId(e.channel_id));
                s.messages.remove(&ChannelId(e.channel_id));
            }
            Event::UserChannelAddedEvent(e) => {
                let channel = e
                    .channel_desc
                    .as_ref()
                    .filter(|d| d.channel_id != 0)
                    .map(|d| Channel::from_desc(d.clone()));
                for p in &e.users {
                    let mut user = User::from_profile(p);
                    if let Some(c) = channel.as_ref().filter(|c| c.dm_peer() == Some(user.id)) {
                        user.dm_channel_id = Some(c.id());
                    }
                    self.upsert_user(user);
                }
                if let Some(c) = channel {
                    s.channels.insert(c.id(), c);
                }
            }
            Event::UserChannelRemovedEvent(e) => {
                if e.user_ids.contains(&self.self_id().get()) {
                    s.channels.remove(&ChannelId(e.channel_id));
                }
            }
            Event::UserClanRemovedEvent(e) => {
                if e.user_ids.contains(&self.self_id().get()) {
                    s.clans.remove(&ClanId(e.clan_id));
                    s.channels.retain(|c| c.clan_id().get() != e.clan_id);
                }
            }
            Event::UserProfileUpdatedEvent(e) => {
                s.users.update(&UserId(e.user_id), |u| u.apply_profile(e));
            }
            Event::ClanUpdatedEvent(e) => {
                s.clans.update(&ClanId(e.clan_id), |c| c.apply_update(e));
            }
            Event::ChannelMessage(m) => self.observe_message(m),
            Event::Lagged { .. } | Event::Connected { reconnect: true } => self.clear_entities(),
            _ => {}
        }
    }

    /// Starts a background task applying every client event with [`Cache::apply_event`]. Idempotent.
    /// The task is owned by this cache's `TaskTracker` and stops on [`Cache::close`], when the last
    /// [`Cache`] clone is dropped, or on [`Event::Closed`]. Must be called inside a Tokio runtime.
    ///
    /// # Errors
    /// [`Error::Closed`] after [`Cache::close`].
    pub fn spawn_event_sync(&self) -> Result<()> {
        if self.inner.cancel.is_cancelled() {
            return Err(Error::Closed);
        }
        if self.inner.syncing.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        // Subscribe before spawning so no event between this call and the task start is missed.
        let mut events = self.inner.client.events();
        let cancel = self.inner.cancel.clone();
        let weak: Weak<Shared> = Arc::downgrade(&self.inner);
        self.inner.tracker.spawn(async move {
            loop {
                let next = tokio::select! {
                    () = cancel.cancelled() => break,
                    ev = events.next() => ev,
                };
                let Some(event) = next else { break };
                let Some(inner) = weak.upgrade() else { break };
                Cache { inner }.apply_event(&event);
                if matches!(event, Event::Closed) {
                    break;
                }
            }
            tracing::debug!("cache event sync stopped");
        });
        Ok(())
    }

    /// Stops the sync task and waits for it. Cached data stays readable; [`Cache::spawn_event_sync`]
    /// fails afterwards.
    pub async fn close(&self) {
        self.inner.cancel.cancel();
        self.inner.tracker.close();
        self.inner.tracker.wait().await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use std::sync::atomic::AtomicUsize;

    use futures_util::FutureExt as _;
    use tokio::sync::oneshot;

    use super::*;

    fn store(capacity: usize, ttl: Option<Duration>) -> Store<u32, String> {
        Store::new(CacheConfig {
            capacity,
            ttl,
            messages_per_channel: 0,
        })
    }

    #[test]
    fn lru_evicts_the_least_recently_used() {
        let s = store(2, None);
        s.insert(1, "a".into());
        s.insert(2, "b".into());
        assert_eq!(s.get(&1).as_deref(), Some("a")); // 1 is now newer than 2
        s.insert(3, "c".into());
        assert_eq!(s.get(&2), None);
        assert_eq!(s.get(&1).as_deref(), Some("a"));
        assert_eq!(s.get(&3).as_deref(), Some("c"));
        s.insert(1, "a2".into()); // overwrite does not evict
        assert_eq!(s.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn entries_expire_after_the_ttl() {
        let s = store(10, Some(Duration::from_secs(5)));
        s.insert(1, "a".into());
        tokio::time::advance(Duration::from_secs(4)).await;
        assert!(s.get(&1).is_some());
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(s.get(&1).is_none());
        assert_eq!(s.len(), 0);
    }

    #[tokio::test]
    async fn concurrent_misses_share_one_fetch_and_its_error() {
        #![allow(clippy::many_single_char_names)]
        let s = store(10, None);
        let calls = AtomicUsize::new(0);
        let (tx, rx) = oneshot::channel::<()>();
        let rx = std::sync::Mutex::new(Some(rx));
        let fetch = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            let r = rx.lock().unwrap().take();
            if let Some(r) = r {
                let _ = r.await;
            }
            Err::<Option<String>, _>(Error::Server {
                code: 5,
                message: "boom".into(),
            })
        };
        let release = async {
            tokio::task::yield_now().await;
            tx.send(()).unwrap();
        };
        let (a, b, c, d, ()) = tokio::join!(
            s.get_or_fetch(&1, fetch),
            s.get_or_fetch(&1, fetch),
            s.get_or_fetch(&1, fetch),
            s.get_or_fetch(&1, fetch),
            release
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for r in [a, b, c, d] {
            assert!(matches!(r, Err(Error::Server { code: 5, .. })), "{r:?}");
        }
        // errors are not cached
        let v = s
            .get_or_fetch(&1, || async { Ok(Some("x".to_owned())) })
            .await
            .unwrap();
        assert_eq!(v.as_deref(), Some("x"));
        assert_eq!(s.get(&1).as_deref(), Some("x"));
    }

    #[tokio::test]
    async fn a_write_during_a_fetch_wins_over_the_fetch_result() {
        let s = store(10, None);
        let (tx, rx) = oneshot::channel::<()>();
        let fetch = s.get_or_fetch(&1, || async {
            let _ = rx.await;
            Ok(Some("stale".to_owned()))
        });
        let write = async {
            tokio::task::yield_now().await;
            s.insert(1, "event".into());
            tx.send(()).unwrap();
        };
        let (got, ()) = tokio::join!(fetch, write);
        assert_eq!(got.unwrap().as_deref(), Some("stale")); // the caller still gets its answer
        assert_eq!(s.get(&1).as_deref(), Some("event"));

        // invalidation during a fetch: the result is not cached
        let (tx, rx) = oneshot::channel::<()>();
        s.remove(&1);
        let fetch = s.get_or_fetch(&1, || async {
            let _ = rx.await;
            Ok(Some("old".to_owned()))
        });
        let inval = async {
            tokio::task::yield_now().await;
            s.remove(&1);
            tx.send(()).unwrap();
        };
        let (got, ()) = tokio::join!(fetch, inval);
        assert_eq!(got.unwrap().as_deref(), Some("old"));
        assert_eq!(s.get(&1), None);
    }

    #[tokio::test]
    async fn a_cancelled_leader_hands_over_to_a_waiter() {
        let s = store(10, None);
        let leader = s.get_or_fetch(&1, std::future::pending::<Result<Option<String>>>);
        let follower = s.get_or_fetch(&1, || async { Ok(Some("second".to_owned())) });
        let mut leader = Box::pin(leader);
        let mut follower = Box::pin(follower);
        // Poll both once so the second call registers as a follower.
        assert!(leader.as_mut().now_or_never().is_none());
        assert!(follower.as_mut().now_or_never().is_none());
        drop(leader);
        assert_eq!(follower.await.unwrap().as_deref(), Some("second"));
    }

    #[test]
    fn retain_update_and_upsert() {
        let s = store(10, None);
        s.insert(1, "a".into());
        s.insert(2, "bb".into());
        s.retain(|v| v.len() > 1);
        assert_eq!((s.get(&1), s.get(&2).as_deref()), (None, Some("bb")));
        assert!(s.update(&2, |v| v.push('!')));
        assert!(!s.update(&3, |v| v.push('!')));
        s.upsert(2, "zz".into(), |cur, new| cur.push_str(&new));
        assert_eq!(s.get(&2).as_deref(), Some("bb!zz"));
        s.clear();
        assert_eq!(s.len(), 0);
    }
}
