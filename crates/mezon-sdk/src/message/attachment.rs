//! Builders for message attachments and references (replies).
//!
//! Both fill every field of the protobuf message (the Python SDK drops `thumbnail`, `duration`, the
//! avatar, clan nick, display name and `ref_type`).

use mezon_protocol::api::{MessageAttachment, MessageRef};

use super::content::ChannelMessageContent;
use crate::error::{Error, Result};
use crate::id::{MessageId, UserId};

/// Builds a [`MessageAttachment`] (an already uploaded file referenced by URL).
///
/// ```
/// use mezon_sdk::message::AttachmentBuilder;
///
/// let a = AttachmentBuilder::new("https://cdn.example/cat.png")
///     .filename("cat.png")
///     .filetype("image/png")
///     .size(2048)
///     .dimensions(640, 480)
///     .build()?;
/// assert_eq!((a.width, a.height, a.size), (640, 480, 2048));
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct AttachmentBuilder {
    url: String,
    filename: String,
    filetype: String,
    thumbnail: String,
    size: u64,
    width: u32,
    height: u32,
    duration: u32,
}

impl AttachmentBuilder {
    /// Starts an attachment pointing at `url`.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            ..Self::default()
        }
    }

    /// File name shown to users.
    pub fn filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = filename.into();
        self
    }

    /// MIME type, e.g. `image/png`.
    pub fn filetype(mut self, filetype: impl Into<String>) -> Self {
        self.filetype = filetype.into();
        self
    }

    /// Size in bytes (must fit the `int32` wire field).
    pub fn size(mut self, bytes: u64) -> Self {
        self.size = bytes;
        self
    }

    /// Image or video dimensions in pixels.
    pub fn dimensions(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Thumbnail URL.
    pub fn thumbnail(mut self, url: impl Into<String>) -> Self {
        self.thumbnail = url.into();
        self
    }

    /// Video or audio duration in seconds.
    pub fn duration(mut self, seconds: u32) -> Self {
        self.duration = seconds;
        self
    }

    /// Validates and builds the protobuf message.
    pub fn build(self) -> Result<MessageAttachment> {
        if self.url.trim().is_empty() {
            return Err(Error::InvalidInput("attachment url is empty".into()));
        }
        Ok(MessageAttachment {
            filename: self.filename,
            size: int32("size", self.size)?,
            url: self.url,
            filetype: self.filetype,
            width: int32("width", self.width.into())?,
            height: int32("height", self.height.into())?,
            thumbnail: self.thumbnail,
            duration: int32("duration", self.duration.into())?,
        })
    }
}

fn int32(what: &str, v: u64) -> Result<i32> {
    i32::try_from(v)
        .map_err(|_| Error::InvalidInput(format!("attachment {what} {v} exceeds int32")))
}

/// Builds a [`MessageRef`] pointing at an earlier message (a reply when `ref_type` is 0).
///
/// ```
/// use mezon_sdk::{MessageId, UserId};
/// use mezon_sdk::message::{ChannelMessageContent, ReferenceBuilder};
///
/// let r = ReferenceBuilder::reply_to(MessageId(10), UserId(20))
///     .username("bob")
///     .content(&ChannelMessageContent::text("hi"))?
///     .build()?;
/// assert_eq!(r.content, r#"{"t":"hi"}"#);
/// assert_eq!((r.message_ref_id, r.message_sender_id), (10, 20));
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct ReferenceBuilder {
    inner: MessageRef,
}

impl ReferenceBuilder {
    /// A reply (`ref_type` 0) to `message_id`, written by `sender_id`.
    pub fn reply_to(message_id: MessageId, sender_id: UserId) -> Self {
        Self {
            inner: MessageRef {
                message_ref_id: message_id.get(),
                message_sender_id: sender_id.get(),
                ..MessageRef::default()
            },
        }
    }

    /// Reference type (0 = reply).
    pub fn ref_type(mut self, ref_type: i32) -> Self {
        self.inner.ref_type = ref_type;
        self
    }

    /// The source message id (proto field 1; normally left unset when sending).
    pub fn source_message_id(mut self, id: MessageId) -> Self {
        self.inner.message_id = id.get();
        self
    }

    /// The referenced message's content, serialised as a nested JSON string.
    pub fn content(mut self, content: &ChannelMessageContent) -> Result<Self> {
        self.inner.content = content.to_json()?;
        Ok(self)
    }

    /// The referenced message's content as an already serialised JSON string.
    pub fn raw_content(mut self, json: impl Into<String>) -> Self {
        self.inner.content = json.into();
        self
    }

    /// Whether the referenced message has attachments.
    pub fn has_attachment(mut self, yes: bool) -> Self {
        self.inner.has_attachment = yes;
        self
    }

    /// Original sender's username (TS fills it with clan nick, display name or username, in that order).
    pub fn username(mut self, name: impl Into<String>) -> Self {
        self.inner.message_sender_username = name.into();
        self
    }

    /// Original sender's avatar URL.
    pub fn avatar(mut self, url: impl Into<String>) -> Self {
        self.inner.message_sender_avatar = url.into();
        self
    }

    /// Original sender's clan nickname.
    pub fn clan_nick(mut self, nick: impl Into<String>) -> Self {
        self.inner.message_sender_clan_nick = nick.into();
        self
    }

    /// Original sender's display name.
    pub fn display_name(mut self, name: impl Into<String>) -> Self {
        self.inner.message_sender_display_name = name.into();
        self
    }

    /// Validates and builds the protobuf message.
    pub fn build(self) -> Result<MessageRef> {
        if self.inner.message_ref_id == 0 {
            return Err(Error::InvalidInput("reference message id is 0".into()));
        }
        Ok(self.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_fills_all_fields() {
        let a = AttachmentBuilder::new("u")
            .filename("f")
            .filetype("video/mp4")
            .size(1)
            .dimensions(2, 3)
            .thumbnail("t")
            .duration(4)
            .build()
            .unwrap();
        assert_eq!(
            a,
            MessageAttachment {
                filename: "f".into(),
                size: 1,
                url: "u".into(),
                filetype: "video/mp4".into(),
                width: 2,
                height: 3,
                thumbnail: "t".into(),
                duration: 4,
            }
        );
    }

    #[test]
    fn attachment_validation() {
        assert!(AttachmentBuilder::new(" ").build().is_err());
        assert!(
            AttachmentBuilder::new("u")
                .size(u64::from(u32::MAX))
                .build()
                .is_err()
        );
        assert!(
            AttachmentBuilder::new("u")
                .dimensions(u32::MAX, 1)
                .build()
                .is_err()
        );
    }

    #[test]
    fn reference_fills_all_fields() {
        let r = ReferenceBuilder::reply_to(MessageId(1), UserId(2))
            .source_message_id(MessageId(3))
            .ref_type(0)
            .raw_content("{}")
            .has_attachment(true)
            .username("u")
            .avatar("a")
            .clan_nick("c")
            .display_name("d")
            .build()
            .unwrap();
        assert_eq!(
            r,
            MessageRef {
                message_id: 3,
                message_ref_id: 1,
                content: "{}".into(),
                has_attachment: true,
                ref_type: 0,
                message_sender_id: 2,
                message_sender_username: "u".into(),
                message_sender_avatar: "a".into(),
                message_sender_clan_nick: "c".into(),
                message_sender_display_name: "d".into(),
            }
        );
        assert!(
            ReferenceBuilder::reply_to(MessageId(0), UserId(2))
                .build()
                .is_err()
        );
    }
}
