//! Typed realtime operations on [`Client`]: join/leave, messages, reactions, presence.
//!
//! Every method needs an established connection ([`Client::connect`]) and fails with
//! [`Error::Disconnected`] otherwise.

use std::time::Duration;

use bytes::Bytes;
use mezon_protocol::api::MessageReaction;
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{
    ChannelJoin, ChannelLeave, ChannelMessageAck, ClanJoin, CustomStatusEvent, Envelope,
    LastPinMessageEvent, LastSeenMessageEvent, MarkAsRead, MessageTypingEvent, StatusUpdate,
    VoiceJoinedEvent, VoiceLeavedEvent,
};
use prost::Message as _;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::id::{ChannelId, ClanId, MessageId, UserId};
use crate::message::{
    ChannelType, MessageTarget, OutgoingMessage, ephemeral_delete, remove_message,
};

/// Server error code meaning "join the channel first" (reference SDKs retry once after joining).
const NOT_JOINED_CODE: i32 = 3;
const NOT_JOINED_TEXT: &str = "Must join channel before sending messages";
/// `UpdateChannelMessage` bodies above this size get the longer deadline (TS parity).
const LARGE_BODY: usize = 1500;
const LARGE_DEADLINE: Duration = Duration::from_secs(30);

/// Joins to replay after a reconnect.
#[derive(Debug, Default)]
pub(crate) struct Joined {
    clans: std::collections::BTreeSet<i64>,
    channels: std::collections::BTreeSet<(i64, i64, i32, bool)>,
}

fn wrap(message: Msg) -> Envelope {
    Envelope {
        cid: 0,
        message: Some(message),
    }
}

fn is_not_joined(e: &Error) -> bool {
    matches!(e, Error::Server { code, message } if *code == NOT_JOINED_CODE || message.contains(NOT_JOINED_TEXT))
}

fn ack_from(reply: Envelope) -> Result<ChannelMessageAck> {
    match reply.message {
        Some(Msg::ChannelMessageAck(a)) => Ok(a),
        // Some servers answer with the stored message instead of an ack (Python reads this field).
        Some(Msg::ChannelMessage(m)) => Ok(ChannelMessageAck {
            channel_id: m.channel_id,
            message_id: m.message_id,
            code: m.code,
            username: m.username,
            create_time_seconds: m.create_time_seconds,
            update_time_seconds: m.update_time_seconds,
            ..Default::default()
        }),
        other => Err(Error::Protocol(format!(
            "unexpected response to a message send: {:?}",
            other.map(|m| std::mem::discriminant(&m))
        ))),
    }
}

impl Client {
    fn joined_lock(&self) -> std::sync::MutexGuard<'_, Joined> {
        self.inner_joined()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) async fn replay_joins(&self) {
        let (clans, channels) = {
            let j = self.joined_lock();
            (j.clans.clone(), j.channels.clone())
        };
        for clan in clans {
            let msg = Msg::ClanJoin(ClanJoin {
                clan_id: clan,
                is_last_field: false,
            });
            if let Err(e) = self.request_envelope(wrap(msg), None).await {
                tracing::warn!(error = %e, clan, "re-joining clan after reconnect failed");
            }
        }
        for (clan_id, channel_id, channel_type, is_public) in channels {
            let msg = Msg::ChannelJoin(ChannelJoin {
                clan_id,
                channel_id,
                channel_type,
                is_public,
            });
            if let Err(e) = self.request_envelope(wrap(msg), None).await {
                tracing::warn!(error = %e, channel_id, "re-joining channel after reconnect failed");
            }
        }
    }

    async fn fire(&self, message: Msg) -> Result<()> {
        self.send_envelope(wrap(message)).await
    }

    /// Join a clan so its events are delivered.
    ///
    /// # Errors
    /// [`Error::Disconnected`], [`Error::Timeout`] or a server error.
    pub async fn join_clan(&self, clan: ClanId) -> Result<()> {
        let msg = Msg::ClanJoin(ClanJoin {
            clan_id: clan.get(),
            is_last_field: false,
        });
        self.request_envelope(wrap(msg), None).await?;
        self.joined_lock().clans.insert(clan.get());
        Ok(())
    }

    /// Join a channel (required before sending to it; [`Client::send_message`] does this on demand).
    ///
    /// # Errors
    /// As [`Client::join_clan`].
    pub async fn join_channel(
        &self,
        clan: ClanId,
        channel: ChannelId,
        kind: ChannelType,
        is_public: bool,
    ) -> Result<()> {
        let msg = Msg::ChannelJoin(ChannelJoin {
            clan_id: clan.get(),
            channel_id: channel.get(),
            channel_type: kind.as_i32(),
            is_public,
        });
        self.request_envelope(wrap(msg), None).await?;
        self.joined_lock()
            .channels
            .insert((clan.get(), channel.get(), kind.as_i32(), is_public));
        Ok(())
    }

    /// Leave a channel.
    ///
    /// The live gateway currently answers `400 unhandled message` to bot sessions; the channel is still
    /// dropped from the set that is rejoined after a reconnect.
    ///
    /// # Errors
    /// As [`Client::join_clan`].
    pub async fn leave_channel(
        &self,
        clan: ClanId,
        channel: ChannelId,
        kind: ChannelType,
        is_public: bool,
    ) -> Result<()> {
        let msg = Msg::ChannelLeave(ChannelLeave {
            clan_id: clan.get(),
            channel_id: channel.get(),
            channel_type: kind.as_i32(),
            is_public,
        });
        self.joined_lock()
            .channels
            .remove(&(clan.get(), channel.get(), kind.as_i32(), is_public));
        self.request_envelope(wrap(msg), None).await.map(drop)
    }

    async fn join_for(&self, target: &MessageTarget) -> Result<()> {
        self.join_channel(
            target.clan_id,
            target.channel_id,
            target.mode.channel_type(),
            target.is_public,
        )
        .await
    }

    /// Send a message. If the server says the channel was not joined, joins it and retries once.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for invalid content (e.g. over 4000 UTF-16 units), otherwise as
    /// [`Client::join_clan`].
    pub async fn send_message(
        &self,
        target: &MessageTarget,
        message: &OutgoingMessage,
    ) -> Result<ChannelMessageAck> {
        let send = message.to_send(target)?;
        let first = self
            .request_envelope(wrap(Msg::ChannelMessageSend(send.clone())), None)
            .await;
        let reply = match first {
            Err(e) if is_not_joined(&e) => {
                self.join_for(target).await?;
                self.request_envelope(wrap(Msg::ChannelMessageSend(send)), None)
                    .await?
            }
            other => other?,
        };
        ack_from(reply)
    }

    /// Edit a message you sent. `original_create_time_seconds` is the message's creation time (0 if unknown).
    ///
    /// # Errors
    /// As [`Client::send_message`].
    pub async fn update_message(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        message: &OutgoingMessage,
        original_create_time_seconds: u32,
    ) -> Result<ChannelMessageAck> {
        let update = message.to_update(target, message_id, original_create_time_seconds)?;
        let body = Bytes::from(update.encode_to_vec());
        let deadline = (body.len() > LARGE_BODY).then_some(LARGE_DEADLINE);
        let reply = self
            .api_request("UpdateChannelMessage", body, deadline)
            .await?;
        // An empty/unparseable success body still means the edit was accepted.
        let mut ack = ChannelMessageAck::decode(reply).unwrap_or_default();
        if ack.message_id == 0 {
            ack.message_id = message_id.get();
        }
        if ack.channel_id == 0 {
            ack.channel_id = target.channel_id.get();
        }
        Ok(ack)
    }

    /// Delete a message.
    ///
    /// # Errors
    /// As [`Client::send_message`].
    pub async fn delete_message(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        topic_id: Option<MessageId>,
        has_attachment: bool,
    ) -> Result<()> {
        let body = remove_message(target, message_id, topic_id, has_attachment)?;
        self.api_request(
            "DeleteChannelMessage",
            Bytes::from(body.encode_to_vec()),
            None,
        )
        .await
        .map(drop)
    }

    /// Send a message only `receivers` can see (joins and retries once, like [`Client::send_message`]).
    ///
    /// # Errors
    /// As [`Client::send_message`].
    pub async fn send_ephemeral(
        &self,
        target: &MessageTarget,
        message: &OutgoingMessage,
        receivers: &[UserId],
    ) -> Result<ChannelMessageAck> {
        let mut payload = message.to_ephemeral(target, receivers)?;
        // The gateway stores whatever id it is given, and an ephemeral message sent with id 0 can
        // never be edited or deleted (observed live), so the id is chosen here and returned.
        let mut id = 0;
        if let Some(m) = payload.message.as_mut() {
            if m.id == 0 {
                m.id = crate::rpc::snowflake();
            }
            id = m.id;
        }
        let mut ack = self.ephemeral_request(target, payload).await?;
        if ack.message_id == 0 {
            ack.message_id = id;
        }
        Ok(ack)
    }

    /// Replace an ephemeral message.
    ///
    /// `message_id` is the one returned by [`Client::send_ephemeral`].
    ///
    /// # Errors
    /// As [`Client::send_message`].
    pub async fn update_ephemeral(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        message: &OutgoingMessage,
        receivers: &[UserId],
    ) -> Result<ChannelMessageAck> {
        let payload = message.to_ephemeral_update(target, message_id, receivers)?;
        self.ephemeral_request(target, payload).await
    }

    /// Remove an ephemeral message.
    ///
    /// # Errors
    /// As [`Client::send_message`].
    pub async fn delete_ephemeral(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        receivers: &[UserId],
    ) -> Result<ChannelMessageAck> {
        let payload = ephemeral_delete(target, message_id, receivers)?;
        self.ephemeral_request(target, payload).await
    }

    async fn ephemeral_request(
        &self,
        target: &MessageTarget,
        payload: mezon_protocol::rtapi::EphemeralMessageSend,
    ) -> Result<ChannelMessageAck> {
        let first = self
            .request_envelope(wrap(Msg::EphemeralMessageSend(payload.clone())), None)
            .await;
        let reply = match first {
            Err(e) if is_not_joined(&e) => {
                self.join_for(target).await?;
                self.request_envelope(wrap(Msg::EphemeralMessageSend(payload)), None)
                    .await?
            }
            other => other?,
        };
        ack_from(reply)
    }

    /// Add (`remove = false`) or remove a reaction.
    ///
    /// # Errors
    /// As [`Client::join_clan`].
    pub async fn react(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        emoji_id: i64,
        emoji: &str,
        message_sender: UserId,
        remove: bool,
    ) -> Result<()> {
        let reaction = MessageReaction {
            emoji_id,
            emoji: emoji.to_owned(),
            // The wire field is `action`: true means "remove" (TS `action_delete`).
            action: remove,
            count: 1,
            channel_id: target.channel_id.get(),
            message_id: message_id.get(),
            clan_id: target.clan_id.get(),
            mode: target.mode.as_i32(),
            message_sender_id: message_sender.get(),
            is_public: target.is_public,
            ..Default::default()
        };
        self.request_envelope(wrap(Msg::MessageReactionEvent(reaction)), None)
            .await
            .map(drop)
    }

    /// Show the "typing…" indicator (fire-and-forget).
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn send_typing(
        &self,
        target: &MessageTarget,
        topic_id: Option<MessageId>,
    ) -> Result<()> {
        self.fire(Msg::MessageTypingEvent(MessageTypingEvent {
            clan_id: target.clan_id.get(),
            channel_id: target.channel_id.get(),
            mode: target.mode.as_i32(),
            is_public: target.is_public,
            topic_id: topic_id.map_or(0, MessageId::get),
            ..Default::default()
        }))
        .await
    }

    /// Mark a message as the last one seen in a channel (fire-and-forget).
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn mark_last_seen(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        timestamp_seconds: u32,
    ) -> Result<()> {
        self.fire(Msg::LastSeenMessageEvent(LastSeenMessageEvent {
            clan_id: target.clan_id.get(),
            channel_id: target.channel_id.get(),
            message_id: message_id.get(),
            mode: target.mode.as_i32(),
            timestamp_seconds,
            badge_count: 0,
        }))
        .await
    }

    /// Pin (`operation = 1`) or unpin (`operation = 2`) a message (fire-and-forget).
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn set_last_pin(
        &self,
        target: &MessageTarget,
        message_id: MessageId,
        user: UserId,
        operation: i32,
    ) -> Result<()> {
        self.fire(Msg::LastPinMessageEvent(LastPinMessageEvent {
            clan_id: target.clan_id.get(),
            channel_id: target.channel_id.get(),
            message_id: message_id.get(),
            mode: target.mode.as_i32(),
            user_id: user.get(),
            operation,
            is_public: target.is_public,
            ..Default::default()
        }))
        .await
    }

    /// Set the online status text.
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn update_status(&self, status: &str) -> Result<()> {
        self.fire(Msg::StatusUpdate(StatusUpdate {
            status: Some(status.to_owned()),
        }))
        .await
    }

    /// Set a custom status for a clan (`time_reset` in minutes; `no_clear` keeps it until changed).
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn set_custom_status(
        &self,
        clan: ClanId,
        user: UserId,
        status: &str,
        time_reset: i32,
        no_clear: bool,
    ) -> Result<()> {
        self.fire(Msg::CustomStatusEvent(CustomStatusEvent {
            clan_id: clan.get(),
            user_id: user.get(),
            status: status.to_owned(),
            time_reset,
            no_clear,
            ..Default::default()
        }))
        .await
    }

    /// Announce that the bot joined a voice channel (fire-and-forget).
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn send_voice_joined(&self, event: VoiceJoinedEvent) -> Result<()> {
        self.fire(Msg::VoiceJoinedEvent(event)).await
    }

    /// Announce that the bot left a voice channel (fire-and-forget).
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn send_voice_leaved(&self, event: VoiceLeavedEvent) -> Result<()> {
        self.fire(Msg::VoiceLeavedEvent(event)).await
    }

    /// Mark a channel (or a whole category) as read.
    ///
    /// # Errors
    /// [`Error::Disconnected`].
    pub async fn mark_as_read(
        &self,
        clan: ClanId,
        channel: ChannelId,
        category_id: i64,
    ) -> Result<()> {
        self.fire(Msg::MarkAsRead(MarkAsRead {
            channel_id: channel.get(),
            category_id,
            clan_id: clan.get(),
        }))
        .await
    }
}
