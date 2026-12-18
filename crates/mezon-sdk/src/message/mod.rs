//! Building messages: content JSON, UTF-16 entity offsets, attachments, references, interactive
//! components and the realtime protobuf payloads. Everything here is pure data conversion; sending is the
//! client's job.
//!
//! ```
//! use mezon_sdk::{ChannelId, ClanId, UserId};
//! use mezon_sdk::message::{MessageTarget, OutgoingMessage, RichText, StreamMode};
//!
//! let mut text = RichText::new("😀 @Bob hi");
//! text.mention_user(UserId(42), "Bob")?;
//! let target = MessageTarget::new(ClanId(1), ChannelId(2), StreamMode::Channel, true);
//! let send = OutgoingMessage::from(text).to_send(&target)?;
//! assert_eq!((send.mentions[0].s, send.mentions[0].e), (3, 7)); // UTF-16 units
//! # Ok::<(), mezon_sdk::Error>(())
//! ```

mod attachment;
mod content;
pub mod interactive;
mod mention;
mod send;

pub use attachment::{AttachmentBuilder, ReferenceBuilder};
pub use content::{
    ChannelMessageContent, EmojiOnMessage, HashtagOnMessage, MAX_CONTENT_UTF16_UNITS,
    MarkdownOnMessage, MarkdownType, TextRange,
};
pub use mention::{RichText, find_token, role_mention, user_mention, utf16_range, utf16_slice};
pub use send::{
    ChannelType, MessageCode, MessageTarget, OutgoingMessage, StreamMode, ephemeral_delete,
    remove_message,
};
