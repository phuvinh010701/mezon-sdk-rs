//! Ergonomic handles over protocol data: [`Clan`], [`Channel`], [`User`] and [`Message`].
//!
//! They are plain values (ids plus the protocol message they came from) with methods that take a
//! [`Client`] reference, so they hold no back-pointers and cannot form reference cycles.
//! Keep them in a [`Cache`](crate::cache::Cache) or build them from events yourself.
//!
//! ```
//! use mezon_sdk::protocol::api::ChannelMessage;
//! use mezon_sdk::structures::Message;
//!
//! let msg = Message::new(ChannelMessage {
//!     message_id: 1,
//!     channel_id: 2,
//!     sender_id: 3,
//!     username: "bob".into(),
//!     clan_nick: "Bobby".into(),
//!     content: r#"{"t":"hi"}"#.into(),
//!     mode: 2,
//!     ..Default::default()
//! });
//! assert_eq!(msg.sender().name(), "Bobby");
//! assert_eq!(msg.content()?.text.as_deref(), Some("hi"));
//! # Ok::<(), mezon_sdk::Error>(())
//! ```

mod channel;
mod clan;
mod message;
mod user;

pub use channel::{Channel, ChannelKind};
pub use clan::Clan;
pub use message::Message;
pub use user::User;

use crate::client::Client;
use crate::id::UserId;

/// The bot's own user id: the session's, else the configured client id.
pub(crate) fn self_id(client: &Client) -> UserId {
    client
        .session()
        .map_or(client.config().client_id, |s| s.user_id)
}
