//! [`Message`]: a received message with reply/update/delete/react helpers.

use std::sync::Arc;

use mezon_protocol::api::{
    ChannelMessage, MessageAttachment, MessageAttachmentList, MessageMention, MessageMentionList,
    MessageReaction, MessageReactionList, MessageRef, MessageRefList,
};
use mezon_protocol::rtapi::{ChannelMessageAck, ChannelMessageSend};
use prost::Message as _;

use super::User;
use crate::client::Client;
use crate::error::{Error, Result};
use crate::id::{ChannelId, ClanId, MessageId, UserId};
use crate::message::{
    ChannelMessageContent, MessageCode, MessageTarget, OutgoingMessage, ReferenceBuilder,
    StreamMode,
};

/// A received channel message. Cheap to clone (the protocol message is shared).
///
/// ```no_run
/// use mezon_sdk::Event;
/// use mezon_sdk::message::OutgoingMessage;
/// use mezon_sdk::structures::Message;
///
/// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
/// let mut events = client.events();
/// while let Some(event) = events.next().await {
///     if let Event::ChannelMessage(raw) = event {
///         let msg = Message::from(raw);
///         if msg.content()?.text.as_deref() == Some("!ping") {
///             msg.reply(&client, OutgoingMessage::text("pong")).await?;
///         }
///     }
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    raw: Arc<ChannelMessage>,
}

impl From<Arc<ChannelMessage>> for Message {
    fn from(raw: Arc<ChannelMessage>) -> Self {
        Self { raw }
    }
}

impl From<ChannelMessage> for Message {
    fn from(raw: ChannelMessage) -> Self {
        Self::new(raw)
    }
}

impl Message {
    /// Wraps a protocol message.
    #[must_use]
    pub fn new(raw: ChannelMessage) -> Self {
        Self { raw: Arc::new(raw) }
    }

    /// The message the server stored for a send the bot made: the payload that was sent plus what the
    /// ack reports (TS `TextChannel.createMessageFromAck`). `sender` is the bot's user id.
    ///
    /// ```
    /// use mezon_sdk::{ChannelId, ClanId, MessageId, UserId};
    /// use mezon_sdk::message::{MessageTarget, OutgoingMessage, StreamMode};
    /// use mezon_sdk::protocol::rtapi::ChannelMessageAck;
    /// use mezon_sdk::structures::Message;
    ///
    /// let target = MessageTarget::new(ClanId(1), ChannelId(2), StreamMode::Channel, true);
    /// let send = OutgoingMessage::text("hi").to_send(&target)?;
    /// let ack = ChannelMessageAck { channel_id: 2, message_id: 7, create_time_seconds: 100, ..Default::default() };
    /// let msg = Message::from_send(&ack, &send, UserId(5));
    /// assert_eq!((msg.id(), msg.sender_id(), msg.create_time_seconds()), (MessageId(7), UserId(5), 100));
    /// assert_eq!(msg.content()?.text.as_deref(), Some("hi"));
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    #[must_use]
    pub fn from_send(ack: &ChannelMessageAck, send: &ChannelMessageSend, sender: UserId) -> Self {
        let list = |bytes: Vec<u8>| bytes::Bytes::from(bytes);
        Self::new(ChannelMessage {
            clan_id: send.clan_id,
            channel_id: if ack.channel_id == 0 {
                send.channel_id
            } else {
                ack.channel_id
            },
            message_id: ack.message_id,
            code: if ack.code == 0 { send.code } else { ack.code },
            sender_id: sender.get(),
            username: ack.username.clone(),
            content: send.content.clone(),
            clan_logo: ack.clan_logo.clone(),
            category_name: ack.category_name.clone(),
            clan_avatar: send.avatar.clone(),
            mentions: if send.mentions.is_empty() {
                bytes::Bytes::new()
            } else {
                list(
                    MessageMentionList {
                        mentions: send.mentions.clone(),
                    }
                    .encode_to_vec(),
                )
            },
            attachments: if send.attachments.is_empty() {
                bytes::Bytes::new()
            } else {
                list(
                    MessageAttachmentList {
                        attachments: send.attachments.clone(),
                    }
                    .encode_to_vec(),
                )
            },
            references: if send.references.is_empty() {
                bytes::Bytes::new()
            } else {
                list(
                    MessageRefList {
                        refs: send.references.clone(),
                    }
                    .encode_to_vec(),
                )
            },
            create_time_seconds: ack.create_time_seconds,
            update_time_seconds: ack.update_time_seconds,
            mode: send.mode,
            is_public: send.is_public,
            topic_id: send.topic_id,
            ..ChannelMessage::default()
        })
    }

    /// The protocol message.
    #[must_use]
    pub fn raw(&self) -> &ChannelMessage {
        &self.raw
    }

    /// Message id.
    #[must_use]
    pub fn id(&self) -> MessageId {
        MessageId(self.raw.message_id)
    }

    /// Channel id.
    #[must_use]
    pub fn channel_id(&self) -> ChannelId {
        ChannelId(self.raw.channel_id)
    }

    /// Clan id (`ClanId(0)` in DMs).
    #[must_use]
    pub fn clan_id(&self) -> ClanId {
        ClanId(self.raw.clan_id)
    }

    /// Sender id.
    #[must_use]
    pub fn sender_id(&self) -> UserId {
        UserId(self.raw.sender_id)
    }

    /// The topic the message belongs to, if any.
    #[must_use]
    pub fn topic_id(&self) -> Option<MessageId> {
        (self.raw.topic_id != 0).then_some(MessageId(self.raw.topic_id))
    }

    /// Message code (chat, update, removal, ephemeral, ...).
    #[must_use]
    pub fn code(&self) -> MessageCode {
        MessageCode(self.raw.code)
    }

    /// Stream mode wire value (see [`StreamMode`]).
    #[must_use]
    pub fn mode(&self) -> i32 {
        self.raw.mode
    }

    /// Whether the message was posted in a public channel.
    #[must_use]
    pub fn is_public(&self) -> bool {
        self.raw.is_public
    }

    /// Creation time in UNIX seconds (`0` when unknown).
    #[must_use]
    pub fn create_time_seconds(&self) -> u32 {
        self.raw.create_time_seconds
    }

    /// Last edit time in UNIX seconds (`0` when never edited or unknown).
    #[must_use]
    pub fn update_time_seconds(&self) -> u32 {
        self.raw.update_time_seconds
    }

    /// The mentions (decoded from the wire list; empty when absent or malformed).
    #[must_use]
    pub fn mentions(&self) -> Vec<MessageMention> {
        MessageMentionList::decode(&self.raw.mentions[..])
            .map_or_else(|_| Vec::new(), |l| l.mentions)
    }

    /// The attachments (decoded from the wire list; empty when absent or malformed).
    #[must_use]
    pub fn attachments(&self) -> Vec<MessageAttachment> {
        MessageAttachmentList::decode(&self.raw.attachments[..])
            .map_or_else(|_| Vec::new(), |l| l.attachments)
    }

    /// The references (replies/forwards; decoded, empty when absent or malformed).
    #[must_use]
    pub fn references(&self) -> Vec<MessageRef> {
        MessageRefList::decode(&self.raw.references[..]).map_or_else(|_| Vec::new(), |l| l.refs)
    }

    /// The reactions (decoded, empty when absent or malformed).
    #[must_use]
    pub fn reactions(&self) -> Vec<MessageReaction> {
        MessageReactionList::decode(&self.raw.reactions[..])
            .map_or_else(|_| Vec::new(), |l| l.reactions)
    }

    /// This message with `create_time_seconds` / `update_time_seconds` filled from `other` where
    /// they are unknown here (TS `Message.update` reads them from the channel cache).
    #[must_use]
    pub fn fill_times_from(mut self, other: &Message) -> Self {
        if self.raw.create_time_seconds == 0 && other.raw.create_time_seconds != 0
            || self.raw.update_time_seconds == 0 && other.raw.update_time_seconds != 0
        {
            let raw = Arc::make_mut(&mut self.raw);
            if raw.create_time_seconds == 0 {
                raw.create_time_seconds = other.raw.create_time_seconds;
            }
            if raw.update_time_seconds == 0 {
                raw.update_time_seconds = other.raw.update_time_seconds;
            }
        }
        self
    }

    /// The sender with the profile fields carried by the message.
    #[must_use]
    pub fn sender(&self) -> User {
        User::from_message(&self.raw)
    }

    /// Parses the JSON content.
    ///
    /// # Errors
    /// [`Error::Protocol`] when the content is not valid content JSON.
    pub fn content(&self) -> Result<ChannelMessageContent> {
        ChannelMessageContent::from_json(&self.raw.content)
    }

    /// Whether the message has attachments.
    #[must_use]
    pub fn has_attachments(&self) -> bool {
        MessageAttachmentList::decode(&self.raw.attachments[..])
            .map_or(!self.raw.attachments.is_empty(), |l| {
                !l.attachments.is_empty()
            })
    }

    /// Where replies and edits go (the message's channel, mode and visibility).
    ///
    /// # Errors
    /// [`Error::Protocol`] for an unknown stream mode, [`Error::InvalidInput`] for channel id 0.
    pub fn target(&self) -> Result<MessageTarget> {
        let mode = StreamMode::from_i32(self.raw.mode)
            .ok_or_else(|| Error::Protocol(format!("unknown stream mode {}", self.raw.mode)))?;
        if self.raw.channel_id == 0 {
            return Err(Error::InvalidInput("message has channel id 0".into()));
        }
        Ok(MessageTarget::new(
            self.clan_id(),
            self.channel_id(),
            mode,
            self.raw.is_public,
        ))
    }

    /// The reference a reply to this message carries (TS `Message.reply`): sender name is
    /// clan nick, else display name, else username; avatar is clan avatar, else avatar; the original
    /// content is embedded as its JSON string.
    ///
    /// ```
    /// use mezon_sdk::protocol::api::ChannelMessage;
    /// use mezon_sdk::structures::Message;
    ///
    /// let msg = Message::new(ChannelMessage {
    ///     message_id: 10, sender_id: 20, username: "bob".into(), display_name: "Bob".into(),
    ///     avatar: "a.png".into(), content: r#"{"t":"hi"}"#.into(), ..Default::default()
    /// });
    /// let r = msg.reply_reference()?;
    /// assert_eq!((r.message_ref_id, r.message_sender_id), (10, 20));
    /// assert_eq!((r.message_sender_username.as_str(), r.message_sender_avatar.as_str()), ("Bob", "a.png"));
    /// assert_eq!(r.content, r#"{"t":"hi"}"#);
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] when the message id is 0.
    pub fn reply_reference(&self) -> Result<MessageRef> {
        let sender = self.sender();
        ReferenceBuilder::reply_to(self.id(), self.sender_id())
            .raw_content(self.raw.content.clone())
            .has_attachment(self.has_attachments())
            .username(sender.name())
            .avatar(sender.avatar_url())
            .clan_nick(sender.clan_nick.clone())
            .display_name(sender.display_name.clone())
            .build()
    }

    /// Replies in the same channel, referencing this message; stays in this message's topic. Returns the
    /// sent message (TS `Message.reply`).
    ///
    /// # Errors
    /// As [`Message::target`], [`Message::reply_reference`] and [`Client::send_message`].
    pub async fn reply(&self, client: &Client, message: OutgoingMessage) -> Result<Message> {
        let message = self.as_reply(message)?;
        let target = self.target()?;
        let send = message.to_send(&target)?;
        let ack = client.send_message(&target, &message).await?;
        Ok(Message::from_send(&ack, &send, super::self_id(client)))
    }

    /// Replies with a message only `receivers` can see, referencing this message and staying in its
    /// topic (TS `TextChannel.sendEphemeral` with `reference_message_id`).
    ///
    /// # Errors
    /// As [`Message::reply`] and [`Client::send_ephemeral`].
    pub async fn reply_ephemeral(
        &self,
        client: &Client,
        message: OutgoingMessage,
        receivers: &[UserId],
    ) -> Result<ChannelMessageAck> {
        let message = self.as_reply(message)?;
        client
            .send_ephemeral(&self.target()?, &message, receivers)
            .await
    }

    fn as_reply(&self, message: OutgoingMessage) -> Result<OutgoingMessage> {
        let message = message.reference(self.reply_reference()?);
        Ok(match self.topic_id() {
            Some(topic) => message.topic(topic),
            None => message,
        })
    }

    /// Replaces this message's content (only works for messages the bot sent) and returns the edited
    /// message: new content, mentions and attachments, times from the ack where it reports them (TS
    /// `Message.update`). The original creation time comes from this value; use
    /// [`Cache::update_message`](crate::cache::Cache::update_message) to fill it from the cache.
    ///
    /// # Errors
    /// As [`Message::target`] and [`Client::update_message`].
    pub async fn update(&self, client: &Client, message: OutgoingMessage) -> Result<Message> {
        let message = match self.topic_id() {
            Some(topic) => message.topic(topic),
            None => message,
        };
        let target = self.target()?;
        let send = message.to_send(&target)?;
        let ack = client
            .update_message(&target, self.id(), &message, self.raw.create_time_seconds)
            .await?;
        let mut raw = (*self.raw).clone();
        raw.content = send.content;
        raw.mentions = if send.mentions.is_empty() {
            bytes::Bytes::new()
        } else {
            MessageMentionList {
                mentions: send.mentions,
            }
            .encode_to_vec()
            .into()
        };
        raw.attachments = if send.attachments.is_empty() {
            bytes::Bytes::new()
        } else {
            MessageAttachmentList {
                attachments: send.attachments,
            }
            .encode_to_vec()
            .into()
        };
        if ack.create_time_seconds != 0 {
            raw.create_time_seconds = ack.create_time_seconds;
        }
        if ack.update_time_seconds != 0 {
            raw.update_time_seconds = ack.update_time_seconds;
        }
        Ok(Message::new(raw))
    }

    /// Deletes this message.
    ///
    /// # Errors
    /// As [`Message::target`] and [`Client::delete_message`].
    pub async fn delete(&self, client: &Client) -> Result<()> {
        client
            .delete_message(
                &self.target()?,
                self.id(),
                self.topic_id(),
                self.has_attachments(),
            )
            .await
    }

    /// Adds (`remove = false`) or removes a reaction.
    ///
    /// # Errors
    /// As [`Message::target`] and [`Client::react`].
    pub async fn react(
        &self,
        client: &Client,
        emoji_id: i64,
        emoji: &str,
        remove: bool,
    ) -> Result<()> {
        client
            .react(
                &self.target()?,
                self.id(),
                emoji_id,
                emoji,
                self.sender_id(),
                remove,
            )
            .await
    }
}
