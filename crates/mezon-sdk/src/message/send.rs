//! Turning an [`OutgoingMessage`] into the realtime protobuf payloads. Pure functions, no I/O.
//!
//! See `docs/research/messages.md` §3 and §6 for the TypeScript reference behaviour.

use mezon_protocol::api::{MessageAttachment, MessageMention, MessageRef};
use mezon_protocol::rtapi::{
    ChannelMessageRemove, ChannelMessageSend, ChannelMessageUpdate, EphemeralMessageSend,
};

use super::content::{ChannelMessageContent, MAX_CONTENT_UTF16_UNITS};
use super::mention::RichText;
use crate::error::{Error, Result};
use crate::id::{ChannelId, ClanId, MessageId, UserId};

/// Channel types (`ChannelType` in the TypeScript SDK).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ChannelType {
    /// Text channel (1).
    Channel,
    /// Group DM (2).
    Group,
    /// Direct message (3).
    Dm,
    /// Google Meet voice channel (4).
    GmeetVoice,
    /// Forum (5).
    Forum,
    /// Streaming channel (6).
    Streaming,
    /// Thread (7).
    Thread,
    /// App channel (8).
    App,
    /// Announcement channel (9).
    Announcement,
    /// Mezon voice channel (10).
    MezonVoice,
}

impl ChannelType {
    /// The wire value.
    #[must_use]
    pub const fn as_i32(self) -> i32 {
        match self {
            Self::Channel => 1,
            Self::Group => 2,
            Self::Dm => 3,
            Self::GmeetVoice => 4,
            Self::Forum => 5,
            Self::Streaming => 6,
            Self::Thread => 7,
            Self::App => 8,
            Self::Announcement => 9,
            Self::MezonVoice => 10,
        }
    }

    /// Parses a wire value.
    #[must_use]
    pub const fn from_i32(v: i32) -> Option<Self> {
        Some(match v {
            1 => Self::Channel,
            2 => Self::Group,
            3 => Self::Dm,
            4 => Self::GmeetVoice,
            5 => Self::Forum,
            6 => Self::Streaming,
            7 => Self::Thread,
            8 => Self::App,
            9 => Self::Announcement,
            10 => Self::MezonVoice,
            _ => return None,
        })
    }

    /// The stream mode used when sending to a channel of this type, or `None` when messages cannot be sent
    /// to it (TS `convertChanneltypeToChannelMode`, including `APP` and `MEZON_VOICE` which Python misses).
    ///
    /// ```
    /// use mezon_sdk::message::{ChannelType, StreamMode};
    ///
    /// assert_eq!(ChannelType::MezonVoice.stream_mode(), Some(StreamMode::Channel));
    /// assert_eq!(ChannelType::Forum.stream_mode(), None);
    /// ```
    #[must_use]
    pub const fn stream_mode(self) -> Option<StreamMode> {
        match self {
            Self::Dm => Some(StreamMode::Dm),
            Self::Group => Some(StreamMode::Group),
            Self::Channel | Self::App | Self::MezonVoice => Some(StreamMode::Channel),
            Self::Thread => Some(StreamMode::Thread),
            _ => None,
        }
    }
}

/// Stream modes (`ChannelStreamMode`), the `mode` field of message payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StreamMode {
    /// Clan channel (2).
    Channel,
    /// Group DM (3).
    Group,
    /// Direct message (4).
    Dm,
    /// Clan-wide (5).
    Clan,
    /// Thread (6).
    Thread,
}

impl StreamMode {
    /// The wire value.
    #[must_use]
    pub const fn as_i32(self) -> i32 {
        match self {
            Self::Channel => 2,
            Self::Group => 3,
            Self::Dm => 4,
            Self::Clan => 5,
            Self::Thread => 6,
        }
    }

    /// Parses a wire value.
    #[must_use]
    pub const fn from_i32(v: i32) -> Option<Self> {
        Some(match v {
            2 => Self::Channel,
            3 => Self::Group,
            4 => Self::Dm,
            5 => Self::Clan,
            6 => Self::Thread,
            _ => return None,
        })
    }

    /// The channel type to join when the server answers "must join channel" (TS `typeFromMode`).
    #[must_use]
    pub const fn channel_type(self) -> ChannelType {
        match self {
            Self::Dm => ChannelType::Dm,
            Self::Group => ChannelType::Group,
            Self::Thread => ChannelType::Thread,
            Self::Channel | Self::Clan => ChannelType::Channel,
        }
    }
}

/// The `code` of a message (`TypeMessage`). Unknown values are representable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct MessageCode(pub i32);

impl MessageCode {
    /// Normal chat message.
    pub const CHAT: Self = Self(0);
    /// Edited message.
    pub const CHAT_UPDATE: Self = Self(1);
    /// Removed message.
    pub const CHAT_REMOVE: Self = Self(2);
    /// Typing indicator.
    pub const TYPING: Self = Self(3);
    /// Indicator.
    pub const INDICATOR: Self = Self(4);
    /// Welcome message.
    pub const WELCOME: Self = Self(5);
    /// Thread created.
    pub const CREATE_THREAD: Self = Self(6);
    /// Pin created.
    pub const CREATE_PIN: Self = Self(7);
    /// Buzz.
    pub const MESSAGE_BUZZ: Self = Self(8);
    /// Topic.
    pub const TOPIC: Self = Self(9);
    /// Audit log.
    pub const AUDIT_LOG: Self = Self(10);
    /// Token transfer notice.
    pub const SEND_TOKEN: Self = Self(11);
    /// Ephemeral message.
    pub const EPHEMERAL: Self = Self(12);
    /// Upcoming event.
    pub const UPCOMING_EVENT: Self = Self(13);
    /// Ephemeral message update.
    pub const UPDATE_EPHEMERAL: Self = Self(14);
    /// Ephemeral message deletion.
    pub const DELETE_EPHEMERAL: Self = Self(15);
    /// Contact card.
    pub const CONTACT: Self = Self(16);
    /// Location.
    pub const LOCATION: Self = Self(17);
    /// Poll.
    pub const POLL: Self = Self(18);
}

/// Where a message goes: the channel and how it is addressed.
///
/// ```
/// use mezon_sdk::{ChannelId, ClanId};
/// use mezon_sdk::message::{ChannelType, MessageTarget};
///
/// let t = MessageTarget::from_channel_type(ClanId(1), ChannelId(2), ChannelType::Thread, true)?;
/// assert_eq!(t.mode.as_i32(), 6);
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MessageTarget {
    /// Clan id; `0` for DMs and groups.
    pub clan_id: ClanId,
    /// Channel id (required, non-zero).
    pub channel_id: ChannelId,
    /// Stream mode.
    pub mode: StreamMode,
    /// `true` for public channels (`!channel_private`).
    pub is_public: bool,
}

impl MessageTarget {
    /// Builds a target.
    #[must_use]
    pub const fn new(
        clan_id: ClanId,
        channel_id: ChannelId,
        mode: StreamMode,
        is_public: bool,
    ) -> Self {
        Self {
            clan_id,
            channel_id,
            mode,
            is_public,
        }
    }

    /// Builds a target, deriving the mode from the channel type.
    pub fn from_channel_type(
        clan_id: ClanId,
        channel_id: ChannelId,
        channel_type: ChannelType,
        is_public: bool,
    ) -> Result<Self> {
        let mode = channel_type.stream_mode().ok_or_else(|| {
            Error::InvalidInput(format!(
                "cannot send messages to a {channel_type:?} channel"
            ))
        })?;
        Ok(Self::new(clan_id, channel_id, mode, is_public))
    }

    /// A direct-message channel (clan `0`, mode DM, private).
    #[must_use]
    pub const fn dm(channel_id: ChannelId) -> Self {
        Self::new(ClanId(0), channel_id, StreamMode::Dm, false)
    }

    fn validate(&self) -> Result<()> {
        if self.channel_id.get() == 0 {
            return Err(Error::InvalidInput("channel id is 0".into()));
        }
        Ok(())
    }
}

/// A message to send, edit or send ephemerally. Build it, then convert with [`to_send`](Self::to_send),
/// [`to_update`](Self::to_update), [`to_ephemeral`](Self::to_ephemeral) or
/// [`to_ephemeral_update`](Self::to_ephemeral_update).
///
/// ```
/// use mezon_sdk::{ChannelId, ClanId, UserId};
/// use mezon_sdk::message::{MessageTarget, OutgoingMessage, RichText, StreamMode};
///
/// let mut text = RichText::new("@Alice hi");
/// text.mention_user(UserId(5), "Alice")?;
/// let msg = OutgoingMessage::from(text).mention_everyone(false);
/// let target = MessageTarget::new(ClanId(1), ChannelId(2), StreamMode::Channel, true);
/// let send = msg.to_send(&target)?;
/// assert_eq!(send.content, r#"{"t":"@Alice hi"}"#);
/// assert_eq!(send.mentions[0].e, 6);
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct OutgoingMessage {
    content: ChannelMessageContent,
    mentions: Vec<MessageMention>,
    attachments: Vec<MessageAttachment>,
    references: Vec<MessageRef>,
    mention_everyone: bool,
    anonymous: bool,
    avatar: String,
    code: MessageCode,
    topic_id: Option<MessageId>,
    max_content_units: usize,
}

impl Default for OutgoingMessage {
    fn default() -> Self {
        Self::new(ChannelMessageContent::default())
    }
}

impl From<RichText> for OutgoingMessage {
    fn from(text: RichText) -> Self {
        let (content, mentions) = text.into_parts();
        Self::new(content).mentions(mentions)
    }
}

impl From<ChannelMessageContent> for OutgoingMessage {
    fn from(content: ChannelMessageContent) -> Self {
        Self::new(content)
    }
}

impl OutgoingMessage {
    /// A message with the given content.
    pub fn new(content: ChannelMessageContent) -> Self {
        Self {
            content,
            mentions: Vec::new(),
            attachments: Vec::new(),
            references: Vec::new(),
            mention_everyone: false,
            anonymous: false,
            avatar: String::new(),
            code: MessageCode::CHAT,
            topic_id: None,
            max_content_units: MAX_CONTENT_UTF16_UNITS,
        }
    }

    /// A text-only message.
    pub fn text(text: impl Into<String>) -> Self {
        Self::new(ChannelMessageContent::text(text))
    }

    /// The content.
    #[must_use]
    pub fn content(&self) -> &ChannelMessageContent {
        &self.content
    }

    /// Replaces the content.
    pub fn with_content(mut self, content: ChannelMessageContent) -> Self {
        self.content = content;
        self
    }

    /// Adds a mention.
    pub fn mention(mut self, mention: MessageMention) -> Self {
        self.mentions.push(mention);
        self
    }

    /// Adds mentions.
    pub fn mentions(mut self, mentions: impl IntoIterator<Item = MessageMention>) -> Self {
        self.mentions.extend(mentions);
        self
    }

    /// Adds an attachment (see [`AttachmentBuilder`](super::AttachmentBuilder)).
    pub fn attachment(mut self, attachment: MessageAttachment) -> Self {
        self.attachments.push(attachment);
        self
    }

    /// Adds a reference (see [`ReferenceBuilder`](super::ReferenceBuilder)).
    pub fn reference(mut self, reference: MessageRef) -> Self {
        self.references.push(reference);
        self
    }

    /// Notifies everyone in the channel (`@here`).
    pub fn mention_everyone(mut self, yes: bool) -> Self {
        self.mention_everyone = yes;
        self
    }

    /// Sends without revealing the sender.
    pub fn anonymous(mut self, yes: bool) -> Self {
        self.anonymous = yes;
        self
    }

    /// Clan avatar URL shown with the message.
    pub fn avatar(mut self, url: impl Into<String>) -> Self {
        self.avatar = url.into();
        self
    }

    /// Message code (defaults to [`MessageCode::CHAT`]; ephemeral conversions set their own).
    pub fn code(mut self, code: MessageCode) -> Self {
        self.code = code;
        self
    }

    /// Posts into a topic (the topic's root message id).
    pub fn topic(mut self, topic_id: MessageId) -> Self {
        self.topic_id = Some(topic_id);
        self
    }

    /// Overrides the content size limit (UTF-16 units, default [`MAX_CONTENT_UTF16_UNITS`]).
    pub fn max_content_units(mut self, limit: usize) -> Self {
        self.max_content_units = limit;
        self
    }

    fn content_json(&self) -> Result<String> {
        self.content.to_json_with_limit(self.max_content_units)
    }

    fn topic_raw(&self) -> i64 {
        self.topic_id.map_or(0, MessageId::get)
    }

    /// The `channel_message_send` payload.
    pub fn to_send(&self, target: &MessageTarget) -> Result<ChannelMessageSend> {
        target.validate()?;
        Ok(ChannelMessageSend {
            clan_id: target.clan_id.get(),
            channel_id: target.channel_id.get(),
            content: self.content_json()?,
            mentions: self.mentions.clone(),
            attachments: self.attachments.clone(),
            references: self.references.clone(),
            mode: target.mode.as_i32(),
            anonymous_message: self.anonymous,
            mention_everyone: self.mention_everyone,
            avatar: self.avatar.clone(),
            is_public: target.is_public,
            code: self.code.0,
            topic_id: self.topic_raw(),
            id: 0,
        })
    }

    /// The `UpdateChannelMessage` body editing `message_id`.
    ///
    /// `original_create_time_seconds` is the edited message's creation time (TS fills it from its cache;
    /// pass `0` when unknown). `is_update_msg_topic` is set when a topic is set.
    pub fn to_update(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        original_create_time_seconds: u32,
    ) -> Result<ChannelMessageUpdate> {
        target.validate()?;
        require_message(message_id)?;
        Ok(ChannelMessageUpdate {
            clan_id: target.clan_id.get(),
            channel_id: target.channel_id.get(),
            message_id: message_id.get(),
            content: self.content_json()?,
            mentions: self.mentions.clone(),
            attachments: self.attachments.clone(),
            mode: target.mode.as_i32(),
            is_public: target.is_public,
            hide_editted: false,
            topic_id: self.topic_raw(),
            is_update_msg_topic: self.topic_id.is_some(),
            create_time_seconds: original_create_time_seconds,
        })
    }

    /// The `ephemeral_message_send` payload, visible only to `receivers` (code [`MessageCode::EPHEMERAL`]).
    pub fn to_ephemeral(
        &self,
        target: &MessageTarget,
        receivers: &[UserId],
    ) -> Result<EphemeralMessageSend> {
        let mut send = self.to_send(target)?;
        send.code = MessageCode::EPHEMERAL.0;
        ephemeral(send, receivers)
    }

    /// Replaces an ephemeral message (code [`MessageCode::UPDATE_EPHEMERAL`], `id` = `message_id`).
    pub fn to_ephemeral_update(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        receivers: &[UserId],
    ) -> Result<EphemeralMessageSend> {
        require_message(message_id)?;
        let mut send = self.to_send(target)?;
        send.code = MessageCode::UPDATE_EPHEMERAL.0;
        send.id = message_id.get();
        ephemeral(send, receivers)
    }
}

/// Deletes an ephemeral message: code [`MessageCode::DELETE_EPHEMERAL`], content `{"t":"deleteEphemeral"}`,
/// no mentions, attachments or references (TS `deleteEphemeral`).
///
/// ```
/// use mezon_sdk::{ChannelId, MessageId, UserId};
/// use mezon_sdk::message::{MessageTarget, ephemeral_delete};
///
/// let e = ephemeral_delete(&MessageTarget::dm(ChannelId(3)), MessageId(9), &[UserId(4)])?;
/// assert_eq!(e.message.map(|m| m.code), Some(15));
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
pub fn ephemeral_delete(
    target: &MessageTarget,
    message_id: MessageId,
    receivers: &[UserId],
) -> Result<EphemeralMessageSend> {
    OutgoingMessage::text("deleteEphemeral")
        .to_ephemeral_update(target, message_id, receivers)
        .map(|mut e| {
            if let Some(m) = e.message.as_mut() {
                m.code = MessageCode::DELETE_EPHEMERAL.0;
            }
            e
        })
}

/// The `DeleteChannelMessage` body removing `message_id`.
///
/// ```
/// use mezon_sdk::{ChannelId, ClanId, MessageId};
/// use mezon_sdk::message::{MessageTarget, StreamMode, remove_message};
///
/// let t = MessageTarget::new(ClanId(1), ChannelId(2), StreamMode::Channel, true);
/// let r = remove_message(&t, MessageId(3), None, false)?;
/// assert_eq!((r.message_id, r.mode), (3, 2));
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
pub fn remove_message(
    target: &MessageTarget,
    message_id: MessageId,
    topic_id: Option<MessageId>,
    has_attachment: bool,
) -> Result<ChannelMessageRemove> {
    target.validate()?;
    require_message(message_id)?;
    Ok(ChannelMessageRemove {
        clan_id: target.clan_id.get(),
        channel_id: target.channel_id.get(),
        message_id: message_id.get(),
        mode: target.mode.as_i32(),
        is_public: target.is_public,
        has_attachment,
        topic_id: topic_id.map_or(0, MessageId::get),
        mentions: bytes::Bytes::new(),
        references: bytes::Bytes::new(),
    })
}

fn require_message(id: MessageId) -> Result<()> {
    if id.get() == 0 {
        return Err(Error::InvalidInput("message id is 0".into()));
    }
    Ok(())
}

fn ephemeral(send: ChannelMessageSend, receivers: &[UserId]) -> Result<EphemeralMessageSend> {
    if receivers.is_empty() {
        return Err(Error::InvalidInput(
            "an ephemeral message needs at least one receiver".into(),
        ));
    }
    if receivers.iter().any(|r| r.get() == 0) {
        return Err(Error::InvalidInput("ephemeral receiver id is 0".into()));
    }
    Ok(EphemeralMessageSend {
        message: Some(send),
        receiver_ids: receivers.iter().map(|r| r.get()).collect(),
    })
}
