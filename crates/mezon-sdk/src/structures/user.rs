//! [`User`]: a user's identity and the profile fields seen so far.

use mezon_protocol::api::ChannelMessage;
use mezon_protocol::rtapi::{UserProfileRedis, UserProfileUpdatedEvent};

use super::Message;

use crate::client::Client;
use crate::error::Result;
use crate::id::{ChannelId, UserId};
use crate::message::{MessageTarget, OutgoingMessage};

/// A user. Profile fields are whatever the SDK has observed (messages, profile events, DM listings);
/// empty strings mean "unknown".
///
/// ```
/// use mezon_sdk::UserId;
/// use mezon_sdk::structures::User;
///
/// let mut u = User::new(UserId(9));
/// u.username = "bob".into();
/// u.display_name = "Bob".into();
/// assert_eq!(u.name(), "Bob");
/// u.clan_nick = "Bobby".into();
/// assert_eq!(u.name(), "Bobby");
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct User {
    /// User id.
    pub id: UserId,
    /// Account username.
    pub username: String,
    /// Display name.
    pub display_name: String,
    /// Account avatar URL.
    pub avatar: String,
    /// Nickname in the clan of the last observed message.
    pub clan_nick: String,
    /// Avatar in the clan of the last observed message.
    pub clan_avatar: String,
    /// The DM channel with this user, once known.
    pub dm_channel_id: Option<ChannelId>,
}

fn set_if_present(dst: &mut String, src: &str) {
    if !src.is_empty() {
        src.clone_into(dst);
    }
}

impl User {
    /// A user known only by id.
    #[must_use]
    pub fn new(id: UserId) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    /// The sender of a message, with the profile fields the message carries.
    #[must_use]
    pub fn from_message(m: &ChannelMessage) -> Self {
        let mut u = Self::new(UserId(m.sender_id));
        u.merge_message(m);
        u
    }

    /// A user from a realtime profile record.
    #[must_use]
    pub fn from_profile(p: &UserProfileRedis) -> Self {
        Self {
            id: UserId(p.user_id),
            username: p.username.clone(),
            display_name: p.display_name.clone(),
            avatar: p.avatar.clone(),
            ..Self::default()
        }
    }

    /// The name to show: clan nickname, else display name, else username (TS reply rule).
    #[must_use]
    pub fn name(&self) -> &str {
        [&self.clan_nick, &self.display_name, &self.username]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or("", String::as_str)
    }

    /// The avatar to show: clan avatar, else account avatar.
    #[must_use]
    pub fn avatar_url(&self) -> &str {
        if self.clan_avatar.is_empty() {
            &self.avatar
        } else {
            &self.clan_avatar
        }
    }

    /// Refreshes profile fields from a message this user sent (non-empty fields win; TS behaviour).
    pub fn merge_message(&mut self, m: &ChannelMessage) {
        if m.sender_id != self.id.get() {
            return;
        }
        set_if_present(&mut self.username, &m.username);
        set_if_present(&mut self.display_name, &m.display_name);
        set_if_present(&mut self.avatar, &m.avatar);
        set_if_present(&mut self.clan_nick, &m.clan_nick);
        set_if_present(&mut self.clan_avatar, &m.clan_avatar);
    }

    /// Refreshes profile fields from another observation of the same user (non-empty fields win).
    pub fn merge(&mut self, other: &User) {
        if other.id != self.id {
            return;
        }
        set_if_present(&mut self.username, &other.username);
        set_if_present(&mut self.display_name, &other.display_name);
        set_if_present(&mut self.avatar, &other.avatar);
        set_if_present(&mut self.clan_nick, &other.clan_nick);
        set_if_present(&mut self.clan_avatar, &other.clan_avatar);
        if other.dm_channel_id.is_some() {
            self.dm_channel_id = other.dm_channel_id;
        }
    }

    /// Applies a `user_profile_updated_event` for this user.
    pub fn apply_profile(&mut self, e: &UserProfileUpdatedEvent) {
        if e.user_id != self.id.get() {
            return;
        }
        set_if_present(&mut self.display_name, &e.display_name);
        set_if_present(&mut self.avatar, &e.avatar);
    }

    /// The DM target, once the DM channel is known.
    #[must_use]
    pub fn dm_target(&self) -> Option<MessageTarget> {
        self.dm_channel_id.map(MessageTarget::dm)
    }

    /// The DM channel with this user, creating (and joining) it on first use.
    ///
    /// # Errors
    /// As [`Client::create_dm_channel`].
    pub async fn ensure_dm(&mut self, client: &Client) -> Result<ChannelId> {
        if let Some(id) = self.dm_channel_id {
            return Ok(id);
        }
        let desc = client.create_dm_channel(self.id).await?;
        let id = ChannelId(desc.channel_id);
        self.dm_channel_id = Some(id);
        Ok(id)
    }

    /// Sends a direct message, creating the DM channel on first use, and returns the sent message (TS
    /// `User.sendDM`).
    ///
    /// ```no_run
    /// use mezon_sdk::UserId;
    /// use mezon_sdk::message::OutgoingMessage;
    /// use mezon_sdk::structures::User;
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let mut user = User::new(UserId(42));
    /// user.send_dm(&client, &OutgoingMessage::text("hi")).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// As [`User::ensure_dm`] and [`Client::send_message`].
    pub async fn send_dm(&mut self, client: &Client, message: &OutgoingMessage) -> Result<Message> {
        let channel = self.ensure_dm(client).await?;
        let target = MessageTarget::dm(channel);
        let send = message.to_send(&target)?;
        let ack = client.send_message(&target, message).await?;
        Ok(Message::from_send(&ack, &send, super::self_id(client)))
    }
}
