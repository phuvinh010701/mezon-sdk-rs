//! Message persistence: the [`MessageStore`] trait, the always-available [`MemoryMessageStore`] and,
//! with the `sqlite-cache` feature, `SqliteMessageStore`.
//!
//! Nothing is persisted unless you ask for it (the TS SDK always creates `./mezon-cache/*.db` and edits
//! `.gitignore`; Python W14). Attach a store to a [`Cache`](crate::cache::Cache) with
//! [`Cache::attach_message_store`](crate::cache::Cache::attach_message_store): every message the cache
//! observes (received events and messages sent through it) is written in the background, and
//! [`Cache::fetch_message`](crate::cache::Cache::fetch_message) falls back to the store on a miss.
//!
//! ```
//! use std::sync::Arc;
//! use mezon_sdk::{ChannelId, MessageId};
//! use mezon_sdk::protocol::api::ChannelMessage;
//! use mezon_sdk::store::{MemoryMessageStore, MessageStore};
//!
//! # async fn demo() -> mezon_sdk::Result<()> {
//! let store = MemoryMessageStore::new(1_000);
//! store.save(Arc::new(ChannelMessage { channel_id: 2, message_id: 9, ..Default::default() })).await?;
//! assert!(store.get(ChannelId(2), MessageId(9)).await?.is_some());
//! # Ok(()) }
//! ```

#[cfg(feature = "sqlite-cache")]
mod sqlite;

use std::fmt;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use mezon_protocol::api::ChannelMessage;

use crate::cache::{CacheConfig, Store};
use crate::error::{Error, Result};
use crate::id::{ChannelId, MessageId};

#[cfg(feature = "sqlite-cache")]
pub use sqlite::{SCHEMA_VERSION, SqliteMessageStore};

/// Where observed messages are persisted. Implementations must be cheap to call concurrently; the cache
/// writes from one background task and reads from the caller's task.
///
/// Methods return boxed futures so the trait is object safe (`Arc<dyn MessageStore>`).
pub trait MessageStore: Send + Sync + fmt::Debug + 'static {
    /// Inserts or replaces a message, keyed by `(channel_id, message_id)`.
    fn save(&self, message: Arc<ChannelMessage>) -> BoxFuture<'_, Result<()>>;

    /// A stored message.
    fn get(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> BoxFuture<'_, Result<Option<ChannelMessage>>>;

    /// Removes a message (no error when it is absent).
    fn remove(&self, channel: ChannelId, message: MessageId) -> BoxFuture<'_, Result<()>>;

    /// Up to `limit` most recent messages of a channel, newest first (by message id, which is
    /// time-ordered).
    fn recent(
        &self,
        channel: ChannelId,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<ChannelMessage>>>;
}

/// The error a store reports for a storage failure.
///
/// The SDK has no dedicated storage error variant yet, so storage failures are reported as
/// [`Error::Network`] with context `"message store"` (they are I/O failures and may be retryable).
#[cfg_attr(not(feature = "sqlite-cache"), allow(dead_code))]
pub(crate) fn storage_error(source: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::Network {
        context: "message store",
        source: Box::new(source),
    }
}

/// A bounded in-memory [`MessageStore`] (least recently used messages are evicted beyond `capacity`).
/// Useful in tests and as a reference implementation; it does not survive a restart.
pub struct MemoryMessageStore {
    map: Store<(ChannelId, MessageId), Arc<ChannelMessage>>,
}

impl fmt::Debug for MemoryMessageStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryMessageStore")
            .field("len", &self.map.len())
            .finish()
    }
}

impl MemoryMessageStore {
    /// A store holding at most `capacity` messages.
    ///
    /// ```
    /// let store = mezon_sdk::store::MemoryMessageStore::new(100);
    /// assert!(store.is_empty());
    /// ```
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            map: Store::new(CacheConfig::default().capacity(capacity)),
        }
    }

    /// Number of stored messages.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether the store is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl MessageStore for MemoryMessageStore {
    fn save(&self, message: Arc<ChannelMessage>) -> BoxFuture<'_, Result<()>> {
        let key = (ChannelId(message.channel_id), MessageId(message.message_id));
        self.map.insert(key, message);
        Box::pin(async { Ok(()) })
    }

    fn get(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> BoxFuture<'_, Result<Option<ChannelMessage>>> {
        let found = self.map.get(&(channel, message)).map(|m| (*m).clone());
        Box::pin(async move { Ok(found) })
    }

    fn remove(&self, channel: ChannelId, message: MessageId) -> BoxFuture<'_, Result<()>> {
        self.map.remove(&(channel, message));
        Box::pin(async { Ok(()) })
    }

    fn recent(
        &self,
        channel: ChannelId,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<ChannelMessage>>> {
        let mut all = self.map.values_where(|(c, _)| *c == channel);
        all.sort_by_key(|m| std::cmp::Reverse(m.message_id));
        all.truncate(limit);
        let out = all.into_iter().map(|m| (*m).clone()).collect();
        Box::pin(async move { Ok(out) })
    }
}
