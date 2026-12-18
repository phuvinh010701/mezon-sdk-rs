//! [`Channel`]: a channel description plus channel-scoped operations.

use mezon_protocol::api::ChannelDescription;
use mezon_protocol::rtapi::{ChannelCreatedEvent, ChannelMessageAck, ChannelUpdatedEvent};

use super::Message;
use crate::agent::PlayMediaRequest;

use crate::client::Client;
use crate::error::Result;
use crate::id::{ChannelId, ClanId, MessageId, UserId};
use crate::message::{ChannelType, MessageTarget, OutgoingMessage};

/// What kind of channel a [`Channel`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ChannelKind {
    /// A clan text channel (also app channels).
    Text,
    /// A one-to-one direct message channel.
    Dm,
    /// A group direct message channel.
    Group,
    /// A thread under a text channel.
    Thread,
    /// A voice channel (Google Meet or Mezon voice).
    Voice,
    /// Any other channel type (forum, streaming, announcement, unknown), with its wire value.
    Other(i32),
}

impl ChannelKind {
    /// Classifies a wire channel type.
    ///
    /// ```
    /// use mezon_sdk::structures::ChannelKind;
    ///
    /// assert_eq!(ChannelKind::from_wire(3), ChannelKind::Dm);
    /// assert_eq!(ChannelKind::from_wire(99), ChannelKind::Other(99));
    /// ```
    #[must_use]
    pub fn from_wire(channel_type: i32) -> Self {
        match ChannelType::from_i32(channel_type) {
            Some(ChannelType::Channel | ChannelType::App) => Self::Text,
            Some(ChannelType::Dm) => Self::Dm,
            Some(ChannelType::Group) => Self::Group,
            Some(ChannelType::Thread) => Self::Thread,
            Some(ChannelType::GmeetVoice | ChannelType::MezonVoice) => Self::Voice,
            _ => Self::Other(channel_type),
        }
    }
}

/// A channel: text, thread, DM, group or voice.
///
/// ```
/// use mezon_sdk::{ChannelId, ClanId};
/// use mezon_sdk::protocol::api::ChannelDescription;
/// use mezon_sdk::structures::{Channel, ChannelKind};
///
/// let ch = Channel::from_desc(ChannelDescription {
///     clan_id: 1, channel_id: 2, r#type: 7, channel_label: "help".into(), ..Default::default()
/// });
/// assert_eq!((ch.id(), ch.kind(), ch.name()), (ChannelId(2), ChannelKind::Thread, "help"));
/// let target = ch.target()?;
/// assert_eq!((target.clan_id, target.mode.as_i32(), target.is_public), (ClanId(1), 6, true));
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    desc: ChannelDescription,
}

impl From<ChannelDescription> for Channel {
    fn from(desc: ChannelDescription) -> Self {
        Self { desc }
    }
}

impl Channel {
    /// Wraps a channel description.
    #[must_use]
    pub fn from_desc(desc: ChannelDescription) -> Self {
        Self { desc }
    }

    /// Builds a channel from a `channel_created_event`.
    #[must_use]
    pub fn from_created(e: &ChannelCreatedEvent) -> Self {
        Self::from_desc(ChannelDescription {
            clan_id: e.clan_id,
            parent_id: e.parent_id,
            channel_id: e.channel_id,
            category_id: e.category_id,
            r#type: e.channel_type,
            creator_id: e.creator_id,
            channel_label: e.channel_label.clone(),
            channel_private: e.channel_private,
            clan_name: e.clan_name.clone(),
            app_id: e.app_id,
            channel_avatar: e.channel_avatar.clone(),
            ..ChannelDescription::default()
        })
    }

    /// Channel id.
    #[must_use]
    pub fn id(&self) -> ChannelId {
        ChannelId(self.desc.channel_id)
    }

    /// Clan id (`ClanId(0)` for DMs and groups).
    #[must_use]
    pub fn clan_id(&self) -> ClanId {
        ClanId(self.desc.clan_id)
    }

    /// Channel label.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.desc.channel_label
    }

    /// The kind of channel.
    #[must_use]
    pub fn kind(&self) -> ChannelKind {
        ChannelKind::from_wire(self.desc.r#type)
    }

    /// The precise channel type, when known.
    #[must_use]
    pub fn channel_type(&self) -> Option<ChannelType> {
        ChannelType::from_i32(self.desc.r#type)
    }

    /// Whether the channel is private.
    #[must_use]
    pub fn is_private(&self) -> bool {
        self.desc.channel_private != 0
    }

    /// Parent channel of a thread.
    #[must_use]
    pub fn parent_id(&self) -> Option<ChannelId> {
        (self.desc.parent_id != 0).then_some(ChannelId(self.desc.parent_id))
    }

    /// The category the channel belongs to.
    #[must_use]
    pub fn category_id(&self) -> Option<i64> {
        (self.desc.category_id != 0).then_some(self.desc.category_id)
    }

    /// The category name (empty when unknown).
    #[must_use]
    pub fn category_name(&self) -> &str {
        &self.desc.category_name
    }

    /// The voice room code of a voice channel (empty otherwise).
    #[must_use]
    pub fn meeting_code(&self) -> &str {
        &self.desc.meeting_code
    }

    /// Replaces the description with a fresher one for the same channel (TS `updateFromDesc`);
    /// ignored for another channel id.
    pub fn update_from_desc(&mut self, desc: ChannelDescription) {
        if desc.channel_id == self.desc.channel_id {
            self.desc = desc;
        }
    }

    /// The other participant of a one-to-one DM.
    #[must_use]
    pub fn dm_peer(&self) -> Option<UserId> {
        match self.kind() {
            ChannelKind::Dm => self.desc.user_ids.first().map(|&u| UserId(u)),
            _ => None,
        }
    }

    /// The protocol description.
    #[must_use]
    pub fn desc(&self) -> &ChannelDescription {
        &self.desc
    }

    /// Unwraps the protocol description.
    #[must_use]
    pub fn into_desc(self) -> ChannelDescription {
        self.desc
    }

    /// Where messages to this channel go.
    ///
    /// # Errors
    /// [`Error::InvalidInput`](crate::Error::InvalidInput) for channel types that cannot receive
    /// messages (forum, streaming, unknown).
    pub fn target(&self) -> Result<MessageTarget> {
        let kind = ChannelType::from_i32(self.desc.r#type).ok_or_else(|| {
            crate::Error::InvalidInput(format!("unknown channel type {}", self.desc.r#type))
        })?;
        MessageTarget::from_channel_type(self.clan_id(), self.id(), kind, !self.is_private())
    }

    /// Applies a `channel_updated_event` for this channel (ignored for another channel or an error
    /// event). Fields the event does not carry (clan name, avatars, last messages) are kept.
    pub fn apply_update(&mut self, e: &ChannelUpdatedEvent) {
        if e.channel_id != self.desc.channel_id || e.is_error {
            return;
        }
        let d = &mut self.desc;
        if e.clan_id != 0 {
            d.clan_id = e.clan_id;
        }
        d.category_id = e.category_id;
        d.parent_id = e.parent_id;
        if e.creator_id != 0 {
            d.creator_id = e.creator_id;
        }
        if !e.channel_label.is_empty() {
            d.channel_label.clone_from(&e.channel_label);
        }
        if e.channel_type != 0 {
            d.r#type = e.channel_type;
        }
        d.channel_private = i32::from(e.channel_private);
        d.meeting_code.clone_from(&e.meeting_code);
        d.app_id = e.app_id;
        d.e2ee = e.e2ee;
        d.topic.clone_from(&e.topic);
        d.age_restricted = e.age_restricted;
        d.active = e.active;
        if !e.user_ids.is_empty() {
            d.user_ids.clone_from(&e.user_ids);
        }
        d.channel_avatar.clone_from(&e.channel_avatar);
    }

    /// Joins the channel.
    ///
    /// # Errors
    /// [`Error::InvalidInput`](crate::Error::InvalidInput) for an unknown channel type, otherwise as
    /// [`Client::join_channel`].
    pub async fn join(&self, client: &Client) -> Result<()> {
        let kind = ChannelType::from_i32(self.desc.r#type).ok_or_else(|| {
            crate::Error::InvalidInput(format!("unknown channel type {}", self.desc.r#type))
        })?;
        client
            .join_channel(self.clan_id(), self.id(), kind, !self.is_private())
            .await
    }

    /// Leaves the channel. The live gateway currently refuses this to bots, see
    /// [`Client::leave_channel`].
    ///
    /// # Errors
    /// [`Error::InvalidInput`](crate::Error::InvalidInput) for an unknown channel type, otherwise as
    /// [`Client::leave_channel`].
    pub async fn leave(&self, client: &Client) -> Result<()> {
        let kind = ChannelType::from_i32(self.desc.r#type).ok_or_else(|| {
            crate::Error::InvalidInput(format!("unknown channel type {}", self.desc.r#type))
        })?;
        client
            .leave_channel(self.clan_id(), self.id(), kind, !self.is_private())
            .await
    }

    /// Sends a message to this channel and returns it as the server stored it (TS
    /// `TextChannel.send`). To keep it for later edits, see
    /// [`Cache::send`](crate::cache::Cache::send).
    ///
    /// ```no_run
    /// use mezon_sdk::ChannelId;
    /// use mezon_sdk::message::OutgoingMessage;
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let channel = mezon_sdk::structures::Channel::from_desc(client.channel_detail(ChannelId(2)).await?);
    /// let sent = channel.send(&client, &OutgoingMessage::text("hello")).await?;
    /// sent.update(&client, OutgoingMessage::text("hello, edited")).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// As [`Channel::target`] and [`Client::send_message`].
    pub async fn send(&self, client: &Client, message: &OutgoingMessage) -> Result<Message> {
        let target = self.target()?;
        let send = message.to_send(&target)?;
        let ack = client.send_message(&target, message).await?;
        Ok(Message::from_send(&ack, &send, super::self_id(client)))
    }

    /// Sends a message only `receivers` can see. To reply ephemerally to a message (TS
    /// `reference_message_id`), use [`Message::reply_ephemeral`].
    ///
    /// # Errors
    /// As [`Channel::target`] and [`Client::send_ephemeral`].
    pub async fn send_ephemeral(
        &self,
        client: &Client,
        message: &OutgoingMessage,
        receivers: &[UserId],
    ) -> Result<ChannelMessageAck> {
        client
            .send_ephemeral(&self.target()?, message, receivers)
            .await
    }

    /// Replaces an ephemeral message sent to `receivers`.
    ///
    /// # Errors
    /// As [`Channel::target`] and [`Client::update_ephemeral`].
    pub async fn update_ephemeral(
        &self,
        client: &Client,
        message_id: MessageId,
        message: &OutgoingMessage,
        receivers: &[UserId],
    ) -> Result<ChannelMessageAck> {
        client
            .update_ephemeral(&self.target()?, message_id, message, receivers)
            .await
    }

    /// Removes an ephemeral message sent to `receivers`.
    ///
    /// # Errors
    /// As [`Channel::target`] and [`Client::delete_ephemeral`].
    pub async fn delete_ephemeral(
        &self,
        client: &Client,
        message_id: MessageId,
        receivers: &[UserId],
    ) -> Result<ChannelMessageAck> {
        client
            .delete_ephemeral(&self.target()?, message_id, receivers)
            .await
    }

    /// Plays a media URL in this voice channel's room (TS `TextChannel.playMedia`).
    ///
    /// # Errors
    /// [`Error::InvalidInput`](crate::Error::InvalidInput) when the channel has no meeting code (not a
    /// voice channel), otherwise as [`Client::play_media`].
    pub async fn play_media(
        &self,
        client: &Client,
        url: &str,
        participant_identity: &str,
        participant_name: &str,
        name: &str,
    ) -> Result<serde_json::Value> {
        if self.desc.meeting_code.is_empty() {
            return Err(crate::Error::InvalidInput(
                "channel has no meeting code (not a voice channel)".into(),
            ));
        }
        let request = PlayMediaRequest::new(
            self.desc.meeting_code.clone(),
            participant_identity,
            participant_name,
            url,
            name,
        );
        client.play_media(&request).await
    }
}
