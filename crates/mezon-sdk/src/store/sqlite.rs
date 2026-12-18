//! [`SqliteMessageStore`]: a [`MessageStore`] in a SQLite file (feature `sqlite-cache`).

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::future::BoxFuture;
use mezon_protocol::api::ChannelMessage;
use prost::Message as _;
use rusqlite::{Connection, OptionalExtension as _, params};

use super::{MessageStore, storage_error};
use crate::error::{Error, Result};
use crate::id::{ChannelId, MessageId};

/// Migrations, applied in order; `PRAGMA user_version` records how many ran. Append only, never edit.
const MIGRATIONS: &[&str] = &[
    // v1: one row per message; the full protobuf in `payload`, a few columns for queries.
    "CREATE TABLE messages (
        channel_id          INTEGER NOT NULL,
        message_id          INTEGER NOT NULL,
        clan_id             INTEGER NOT NULL,
        sender_id           INTEGER NOT NULL,
        topic_id            INTEGER NOT NULL,
        code                INTEGER NOT NULL,
        create_time_seconds INTEGER NOT NULL,
        update_time_seconds INTEGER NOT NULL,
        payload             BLOB    NOT NULL,
        PRIMARY KEY (channel_id, message_id)
    ) WITHOUT ROWID;",
];

/// The schema version this SDK writes (`PRAGMA user_version`).
#[allow(clippy::cast_possible_truncation)] // a handful of migrations
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

/// A [`MessageStore`] backed by a SQLite database file.
///
/// The file is created only at the path you pass (no default location, no `.gitignore` edits).
/// Every database call runs on Tokio's blocking pool, never on an async worker thread. The schema is
/// versioned with `PRAGMA user_version` and migrated forward on open; a file written by a newer SDK is
/// refused. Messages are stored as their protobuf encoding, so no field is lost.
///
/// ```no_run
/// use std::sync::Arc;
/// use mezon_sdk::cache::Cache;
/// use mezon_sdk::store::SqliteMessageStore;
///
/// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
/// let store = SqliteMessageStore::open("bot-data/messages.db").await?;
/// let cache = Cache::new(client);
/// cache.attach_message_store(Arc::new(store))?;
/// cache.spawn_event_sync()?;
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct SqliteMessageStore {
    conn: Arc<Mutex<Connection>>,
    path: Arc<PathBuf>,
}

impl fmt::Debug for SqliteMessageStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteMessageStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let current: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(storage_error)?;
    if current > SCHEMA_VERSION {
        return Err(Error::InvalidInput(format!(
            "message store schema version {current} is newer than this SDK supports ({SCHEMA_VERSION})"
        )));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction().map_err(storage_error)?;
        tx.execute_batch(sql).map_err(storage_error)?;
        tx.pragma_update(
            None,
            "user_version",
            i64::try_from(i + 1).unwrap_or(i64::MAX),
        )
        .map_err(storage_error)?;
        tx.commit().map_err(storage_error)?;
    }
    Ok(())
}

fn decode(payload: &[u8]) -> Result<ChannelMessage> {
    ChannelMessage::decode(payload)
        .map_err(|e| Error::Protocol(format!("stored message is not decodable: {e}")))
}

fn limit_i64(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

impl SqliteMessageStore {
    /// Opens (creating if needed) the database at `path` and migrates its schema. The parent
    /// directory must exist.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a database written by a newer SDK; [`Error::Network`] with context
    /// `"message store"` when SQLite fails (unreadable file, not a database, ...).
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let p = path.clone();
        let conn = tokio::task::spawn_blocking(move || -> Result<Connection> {
            let mut conn = Connection::open(&p).map_err(storage_error)?;
            conn.busy_timeout(std::time::Duration::from_secs(5))
                .map_err(storage_error)?;
            // WAL lets readers proceed during the background writes; ignore failure (e.g. read-only media).
            let _ = conn.pragma_update(None, "journal_mode", "WAL");
            migrate(&mut conn)?;
            Ok(conn)
        })
        .await
        .map_err(storage_error)??;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: Arc::new(path),
        })
    }

    /// The database path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    async fn with_conn<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().unwrap_or_else(PoisonError::into_inner);
            f(&mut guard)
        })
        .await
        .map_err(storage_error)?
    }

    /// The schema version recorded in the file.
    ///
    /// # Errors
    /// As [`SqliteMessageStore::open`].
    pub async fn schema_version(&self) -> Result<u32> {
        self.with_conn(|c| {
            c.pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(storage_error)
        })
        .await
    }

    /// Number of stored messages.
    ///
    /// # Errors
    /// As [`SqliteMessageStore::open`].
    pub async fn len(&self) -> Result<u64> {
        self.with_conn(|c| {
            c.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
                .map(|n| u64::try_from(n).unwrap_or(0))
                .map_err(storage_error)
        })
        .await
    }

    /// Keeps only the newest `keep_per_channel` messages of every channel; returns how many rows were
    /// deleted. The store never prunes on its own.
    ///
    /// # Errors
    /// As [`SqliteMessageStore::open`].
    pub async fn prune(&self, keep_per_channel: usize) -> Result<u64> {
        let keep = limit_i64(keep_per_channel);
        self.with_conn(move |c| {
            c.execute(
                "DELETE FROM messages WHERE (channel_id, message_id) IN (
                    SELECT channel_id, message_id FROM (
                        SELECT channel_id, message_id, ROW_NUMBER() OVER (
                            PARTITION BY channel_id ORDER BY message_id DESC) AS rn
                        FROM messages)
                    WHERE rn > ?1)",
                params![keep],
            )
            .map(|n| u64::try_from(n).unwrap_or(u64::MAX))
            .map_err(storage_error)
        })
        .await
    }
}

impl MessageStore for SqliteMessageStore {
    fn save(&self, message: Arc<ChannelMessage>) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.with_conn(move |c| {
            let m = &*message;
            c.execute(
                "INSERT OR REPLACE INTO messages (channel_id, message_id, clan_id, sender_id, topic_id,
                    code, create_time_seconds, update_time_seconds, payload)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    m.channel_id,
                    m.message_id,
                    m.clan_id,
                    m.sender_id,
                    m.topic_id,
                    m.code,
                    m.create_time_seconds,
                    m.update_time_seconds,
                    m.encode_to_vec(),
                ],
            )
            .map(drop)
            .map_err(storage_error)
        }))
    }

    fn get(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> BoxFuture<'_, Result<Option<ChannelMessage>>> {
        Box::pin(self.with_conn(move |c| {
            let payload: Option<Vec<u8>> = c
                .query_row(
                    "SELECT payload FROM messages WHERE channel_id = ?1 AND message_id = ?2",
                    params![channel.get(), message.get()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage_error)?;
            payload.as_deref().map(decode).transpose()
        }))
    }

    fn remove(&self, channel: ChannelId, message: MessageId) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.with_conn(move |c| {
            c.execute(
                "DELETE FROM messages WHERE channel_id = ?1 AND message_id = ?2",
                params![channel.get(), message.get()],
            )
            .map(drop)
            .map_err(storage_error)
        }))
    }

    fn recent(
        &self,
        channel: ChannelId,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<ChannelMessage>>> {
        let limit = limit_i64(limit);
        Box::pin(self.with_conn(move |c| {
            let mut stmt = c
                .prepare(
                    "SELECT payload FROM messages WHERE channel_id = ?1
                     ORDER BY message_id DESC LIMIT ?2",
                )
                .map_err(storage_error)?;
            let rows = stmt
                .query_map(params![channel.get(), limit], |r| r.get::<_, Vec<u8>>(0))
                .map_err(storage_error)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(decode(&row.map_err(storage_error)?)?);
            }
            Ok(out)
        }))
    }
}
