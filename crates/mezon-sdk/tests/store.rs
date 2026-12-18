//! `MemoryMessageStore` and (feature `sqlite-cache`) `SqliteMessageStore`.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use std::sync::Arc;

use mezon_protocol::api::ChannelMessage;
use mezon_sdk::store::{MemoryMessageStore, MessageStore};
use mezon_sdk::{ChannelId, MessageId};

fn msg(channel: i64, id: i64, text: &str) -> Arc<ChannelMessage> {
    Arc::new(ChannelMessage {
        clan_id: 1,
        channel_id: channel,
        message_id: id,
        sender_id: 9,
        content: format!(r#"{{"t":"{text}"}}"#),
        create_time_seconds: 100,
        references: vec![1_u8, 2, 3].into(),
        ..Default::default()
    })
}

/// The behaviour every store must have.
async fn contract(store: &dyn MessageStore) {
    store.save(msg(2, 10, "a")).await.unwrap();
    store.save(msg(2, 12, "b")).await.unwrap();
    store.save(msg(2, 11, "c")).await.unwrap();
    store.save(msg(3, 10, "other channel")).await.unwrap();
    assert_eq!(
        store.get(ChannelId(2), MessageId(10)).await.unwrap(),
        Some((*msg(2, 10, "a")).clone())
    );
    // replace
    store.save(msg(2, 10, "a2")).await.unwrap();
    let got = store
        .get(ChannelId(2), MessageId(10))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.content, r#"{"t":"a2"}"#);
    assert_eq!(got.references.as_ref(), [1, 2, 3]);
    // newest first, per channel, limited
    let ids: Vec<i64> = store
        .recent(ChannelId(2), 2)
        .await
        .unwrap()
        .iter()
        .map(|m| m.message_id)
        .collect();
    assert_eq!(ids, [12, 11]);
    store.remove(ChannelId(2), MessageId(12)).await.unwrap();
    store.remove(ChannelId(2), MessageId(999)).await.unwrap(); // absent: no error
    assert!(
        store
            .get(ChannelId(2), MessageId(12))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .get(ChannelId(4), MessageId(10))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(store.recent(ChannelId(3), 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn memory_store_meets_the_contract_and_is_bounded() {
    let store = MemoryMessageStore::new(100);
    contract(&store).await;
    let small = MemoryMessageStore::new(2);
    for id in 1..=3 {
        small.save(msg(2, id, "x")).await.unwrap();
    }
    assert_eq!(small.len(), 2);
    assert!(
        small
            .get(ChannelId(2), MessageId(1))
            .await
            .unwrap()
            .is_none()
    );
    assert!(format!("{small:?}").contains("len"));
}

#[cfg(feature = "sqlite-cache")]
mod sqlite {
    use super::*;
    use mezon_sdk::Error;
    use mezon_sdk::store::{SCHEMA_VERSION, SqliteMessageStore};
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let p = std::env::temp_dir().join(format!(
                "mezon-sdk-store-{tag}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn sqlite_store_meets_the_contract_and_survives_a_reopen() {
        let dir = TempDir::new("contract");
        let path = dir.0.join("messages.db");
        assert!(!path.exists());
        let store = SqliteMessageStore::open(&path).await.unwrap();
        assert!(path.exists());
        assert_eq!(store.path(), path.as_path());
        assert_eq!(store.schema_version().await.unwrap(), SCHEMA_VERSION);
        contract(&store).await;
        assert_eq!(store.len().await.unwrap(), 3);
        assert!(!format!("{store:?}").is_empty());
        drop(store);

        let again = SqliteMessageStore::open(&path).await.unwrap();
        assert_eq!(again.len().await.unwrap(), 3);
        let m = again
            .get(ChannelId(2), MessageId(10))
            .await
            .unwrap()
            .unwrap();
        assert_eq!((m.sender_id, m.create_time_seconds), (9, 100));
    }

    #[tokio::test]
    async fn prune_keeps_the_newest_per_channel() {
        let dir = TempDir::new("prune");
        let store = SqliteMessageStore::open(dir.0.join("m.db")).await.unwrap();
        for id in 1..=5 {
            store.save(msg(2, id, "x")).await.unwrap();
            store.save(msg(3, id, "y")).await.unwrap();
        }
        assert_eq!(store.prune(2).await.unwrap(), 6);
        let ids: Vec<i64> = store
            .recent(ChannelId(2), 10)
            .await
            .unwrap()
            .iter()
            .map(|m| m.message_id)
            .collect();
        assert_eq!(ids, [5, 4]);
        assert_eq!(store.len().await.unwrap(), 4);
    }

    #[tokio::test]
    async fn a_newer_schema_or_a_non_database_is_refused() {
        let dir = TempDir::new("refuse");
        let path = dir.0.join("future.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 99).unwrap();
        }
        assert!(matches!(
            SqliteMessageStore::open(&path).await,
            Err(Error::InvalidInput(_))
        ));

        let junk = dir.0.join("junk.db");
        std::fs::write(&junk, vec![0x42_u8; 4096]).unwrap();
        let err = SqliteMessageStore::open(&junk).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::Network {
                    context: "message store",
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_missing_parent_directory_is_an_error_not_a_surprise_directory() {
        let dir = TempDir::new("noparent");
        let path = dir.0.join("missing").join("m.db");
        assert!(SqliteMessageStore::open(&path).await.is_err());
        assert!(!dir.0.join("missing").exists());
    }

    #[tokio::test]
    async fn a_cache_writes_to_sqlite_in_the_background() {
        // Without a gateway: a Client is only needed to build the Cache; nothing is fetched.
        let config = mezon_sdk::Config::builder()
            .client_id(1_i64)
            .api_key(String::from("k"))
            .build()
            .unwrap();
        let client = mezon_sdk::Client::new(config).unwrap();
        let cache = mezon_sdk::cache::Cache::new(client);
        let dir = TempDir::new("cache");
        let store = Arc::new(SqliteMessageStore::open(dir.0.join("m.db")).await.unwrap());
        cache.attach_message_store(store.clone()).unwrap();
        for id in 1..=50 {
            cache.observe_message(&msg(2, id, "x"));
        }
        cache.close().await;
        assert_eq!(store.len().await.unwrap(), 50);
    }
}
