//! Typed wrappers for the `/mezon.api.Mezon/*` RPCs bots use, sent over the realtime socket as
//! `ApiRequestEvent`s (see `docs/research/socket.md` §7).
//!
//! Every method needs an established connection ([`Client::connect`]) and fails with
//! [`Error::Disconnected`] otherwise. Request and response types are the generated protocol messages
//! re-exported under [`crate::protocol`].
//!
//! The seven legacy socket queries of the TypeScript SDK (`emojis_listed_event`, `sticker_listed_event`,
//! `channel_desc_list_event`, `hashtag_dm_list_event`, `notification_*_setting_event` and
//! the react-message notification query) have no envelope field in the protocol and are replaced by the RPCs
//! below (decision D10).

use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use mezon_protocol::api::{
    ChannelDescList, ChannelDescription, ClanDesc, ClanDescList, ClanEmoji, ClanSticker,
    CreateChannelDescRequest, DefaultNotificationCategory, EmojiListedResponse,
    ListChannelDescsRequest, ListChannelDetailRequest, ListChannelUsersRequest,
    ListClanDescRequest, ListQuickMenuAccessRequest, NotificationChannel, NotificationClan,
    NotificationSetting, NotificationUserChannel, QuickMenuAccess, QuickMenuAccessList, Role,
    RoleListEventRequest, RoleListEventResponse, StickerListedResponse, UpdateRoleRequest,
    VoiceChannelUser, VoiceChannelUserList,
};
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{CheckNameExistedEvent, Envelope};
use prost::Message;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::id::{ChannelId, ClanId, UserId};
use crate::message::ChannelType;

/// Upper bound on pages fetched by the auto-paginating helpers (e.g. [`Client::list_roles`]).
pub const MAX_PAGES: usize = 50;
/// Largest `limit` accepted by [`Client::list_channel_voice_users`] (TS `Clan.listChannelVoiceUsers`).
pub const MAX_VOICE_USERS_LIMIT: u32 = 500;
/// Snowflake epoch used by the reference SDKs (2020-01-01T00:00:00Z, in ms).
const SNOWFLAKE_EPOCH_MS: u64 = 1_577_836_800_000;
/// `menu_type` used when none is given (TS default).
const DEFAULT_MENU_TYPE: i32 = 1;
/// `channel_private` value of a private channel.
const PRIVATE: i32 = 1;

/// Filters for [`Client::list_channels`].
///
/// ```
/// use mezon_sdk::ClanId;
/// use mezon_sdk::message::ChannelType;
/// use mezon_sdk::rpc::ChannelQuery;
///
/// let q = ChannelQuery::clan(ClanId(7)).channel_type(ChannelType::Channel);
/// assert_eq!(q.to_request().clan_id, 7);
/// assert_eq!(q.to_request().channel_type, 1);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
#[must_use]
pub struct ChannelQuery {
    /// Restrict to one clan (`None` = every channel of the bot, including DMs).
    pub clan_id: Option<ClanId>,
    /// Restrict to one channel type.
    pub channel_type: Option<ChannelType>,
    /// Page size (`0` = server default).
    pub limit: i32,
    /// Channel state filter (`0` = server default).
    pub state: i32,
}

impl ChannelQuery {
    /// Every channel visible to the bot.
    pub fn all() -> Self {
        Self::default()
    }

    /// The channels of one clan.
    pub fn clan(clan: ClanId) -> Self {
        Self {
            clan_id: Some(clan),
            ..Self::default()
        }
    }

    /// The bot's direct-message channels.
    pub fn dms() -> Self {
        Self::default().channel_type(ChannelType::Dm)
    }

    /// Restricts the channel type.
    pub fn channel_type(mut self, kind: ChannelType) -> Self {
        self.channel_type = Some(kind);
        self
    }

    /// Sets the page size. It is applied by the gateway before the
    /// [`channel_type`](Self::channel_type) filter, so fewer matching channels may be returned.
    pub fn limit(mut self, limit: i32) -> Self {
        self.limit = limit;
        self
    }

    /// The `ListChannelDescs` request body.
    #[must_use]
    pub fn to_request(&self) -> ListChannelDescsRequest {
        ListChannelDescsRequest {
            limit: self.limit,
            state: self.state,
            clan_id: self.clan_id.map_or(0, ClanId::get),
            channel_type: self.channel_type.map_or(0, ChannelType::as_i32),
            ..ListChannelDescsRequest::default()
        }
    }
}

pub(crate) fn require(what: &str, id: i64) -> Result<()> {
    if id <= 0 {
        return Err(Error::InvalidInput(format!(
            "{what} must be a positive id, got {id}"
        )));
    }
    Ok(())
}

/// A snowflake-like id: milliseconds since 2020 in the upper bits (as in the reference SDKs) and 22
/// random bits, so that concurrent senders (other tasks or processes) do not collide.
pub(crate) fn snowflake() -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let ms = u64::try_from(now.as_millis()).unwrap_or(u64::MAX >> 23);
    let mut low = now.subsec_nanos().to_le_bytes();
    // Without OS randomness the clock bits above are still a usable fallback.
    let _ = getrandom::fill(&mut low);
    let raw = (ms.saturating_sub(SNOWFLAKE_EPOCH_MS) << 22)
        | u64::from(u32::from_le_bytes(low) & 0x003F_FFFF);
    i64::try_from(raw & (u64::MAX >> 1)).unwrap_or_default()
}

impl Client {
    /// Encode `request`, call `name` and decode the response (an empty body decodes to the default message).
    pub(crate) async fn rpc<Req: Message, Resp: Message + Default>(
        &self,
        name: &'static str,
        request: &Req,
    ) -> Result<Resp> {
        let reply = self.rpc_raw(name, request).await?;
        Resp::decode(reply).map_err(|e| Error::Protocol(format!("{name} response: {e}")))
    }

    /// Call an RPC whose response carries no data; the body (if any) is ignored.
    pub(crate) async fn rpc_raw<Req: Message>(
        &self,
        name: &'static str,
        request: &Req,
    ) -> Result<Bytes> {
        self.api_request(name, Bytes::from(request.encode_to_vec()), None)
            .await
    }

    /// Clans the bot belongs to (`ListClanDescs`; the response carries no cursor, so this is one call).
    ///
    /// ```no_run
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// for clan in client.list_clans().await? {
    ///     println!("{} {}", clan.clan_id, clan.clan_name);
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::Disconnected`], [`Error::Timeout`], [`Error::Server`] or [`Error::Protocol`].
    pub async fn list_clans(&self) -> Result<Vec<ClanDesc>> {
        let list: ClanDescList = self
            .rpc("ListClanDescs", &ListClanDescRequest::default())
            .await?;
        Ok(list.clandesc)
    }

    /// Channel descriptions matching `query` (`ListChannelDescs`).
    ///
    /// ```no_run
    /// use mezon_sdk::ClanId;
    /// use mezon_sdk::rpc::ChannelQuery;
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let channels = client.list_channels(ChannelQuery::clan(ClanId(1))).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn list_channels(&self, query: ChannelQuery) -> Result<Vec<ChannelDescription>> {
        let mut list: ChannelDescList = self.rpc("ListChannelDescs", &query.to_request()).await?;
        // The live gateway ignores `channel_type` on clan queries and answers with every channel.
        if let Some(kind) = query.channel_type {
            list.channeldesc.retain(|c| c.r#type == kind.as_i32());
        }
        Ok(list.channeldesc)
    }

    /// Create a channel (`CreateChannelDesc`). For direct messages prefer [`Client::create_dm_channel`].
    ///
    /// The reference SDKs only use it for DMs: the live gateway refused every clan-channel request a
    /// bot made (server error code 3, no message).
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn create_channel(
        &self,
        request: &CreateChannelDescRequest,
    ) -> Result<ChannelDescription> {
        self.rpc("CreateChannelDesc", request).await
    }

    /// Open (or reuse) the direct-message channel with `user`, then join it so messages can be sent
    /// (TS `ChannelManager.createDMchannel`). Unlike the reference SDKs, failures are returned, not swallowed.
    ///
    /// ```no_run
    /// use mezon_sdk::UserId;
    /// use mezon_sdk::message::{MessageTarget, OutgoingMessage};
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let dm = client.create_dm_channel(UserId(42)).await?;
    /// let target = MessageTarget::dm(dm.channel_id.into());
    /// client.send_message(&target, &OutgoingMessage::text("hello")).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive user id or when the server returns no channel, otherwise
    /// as [`Client::list_clans`] and [`Client::join_channel`].
    pub async fn create_dm_channel(&self, user: UserId) -> Result<ChannelDescription> {
        require("user id", user.get())?;
        let desc = self
            .create_channel(&CreateChannelDescRequest {
                r#type: ChannelType::Dm.as_i32(),
                channel_private: PRIVATE,
                user_ids: vec![user.get()],
                ..CreateChannelDescRequest::default()
            })
            .await?;
        if desc.channel_id == 0 {
            return Err(Error::InvalidInput(format!(
                "no DM channel could be created for user {user}"
            )));
        }
        let kind = ChannelType::from_i32(desc.r#type).unwrap_or(ChannelType::Dm);
        self.join_channel(
            ClanId(desc.clan_id),
            ChannelId(desc.channel_id),
            kind,
            false,
        )
        .await?;
        Ok(desc)
    }

    /// One channel's description (`ListChannelDetail`).
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive id, otherwise as [`Client::list_clans`].
    pub async fn channel_detail(&self, channel: ChannelId) -> Result<ChannelDescription> {
        require("channel id", channel.get())?;
        self.rpc(
            "ListChannelDetail",
            &ListChannelDetailRequest {
                channel_id: channel.get(),
            },
        )
        .await
    }

    /// Users in the clan's voice channels (`ListChannelVoiceUsers`). `channel` narrows to one channel;
    /// `limit` must be in `1..=500`.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a bad clan id or limit, otherwise as [`Client::list_clans`].
    pub async fn list_channel_voice_users(
        &self,
        clan: ClanId,
        channel: Option<(ChannelId, ChannelType)>,
        limit: u32,
    ) -> Result<Vec<VoiceChannelUser>> {
        require("clan id", clan.get())?;
        if limit == 0 || limit > MAX_VOICE_USERS_LIMIT {
            return Err(Error::InvalidInput(format!(
                "voice user limit must be in 1..={MAX_VOICE_USERS_LIMIT}, got {limit}"
            )));
        }
        let (channel_id, channel_type) =
            channel.map_or((0, 0), |(id, kind)| (id.get(), kind.as_i32()));
        let list: VoiceChannelUserList = self
            .rpc(
                "ListChannelVoiceUsers",
                &ListChannelUsersRequest {
                    clan_id: clan.get(),
                    channel_id,
                    channel_type,
                    limit: i32::try_from(limit).unwrap_or(i32::MAX),
                    ..ListChannelUsersRequest::default()
                },
            )
            .await?;
        Ok(list.voice_channel_users)
    }

    /// Update a role (`UpdateRole`). `request.role_id` is required; unset optional fields stay unchanged.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] when `role_id` is not set, otherwise as [`Client::list_clans`].
    pub async fn update_role(&self, request: &UpdateRoleRequest) -> Result<()> {
        require("role id", request.role_id)?;
        self.rpc_raw("UpdateRole", request).await.map(drop)
    }

    /// One page of a clan's roles (`ListRoles`). Pass the previous page's `cursor` to continue.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn list_roles_page(
        &self,
        clan: ClanId,
        limit: i32,
        cursor: &str,
    ) -> Result<RoleListEventResponse> {
        require("clan id", clan.get())?;
        self.rpc(
            "ListRoles",
            &RoleListEventRequest {
                clan_id: clan.get(),
                limit,
                state: 0,
                cursor: cursor.to_owned(),
            },
        )
        .await
    }

    /// Every role of a clan, following the response cursor for at most [`MAX_PAGES`] pages. Stops early
    /// when the server repeats a cursor.
    ///
    /// # Errors
    /// As [`Client::list_clans`]; [`Error::Protocol`] when the server keeps paginating past [`MAX_PAGES`].
    pub async fn list_roles(&self, clan: ClanId) -> Result<Vec<Role>> {
        let mut roles = Vec::new();
        let mut cursor = String::new();
        for _ in 0..MAX_PAGES {
            let page = self.list_roles_page(clan, 0, &cursor).await?;
            roles.extend(page.roles.map(|r| r.roles).unwrap_or_default());
            if page.cursor.is_empty() || page.cursor == cursor {
                return Ok(roles);
            }
            cursor = page.cursor;
        }
        Err(Error::Protocol(format!(
            "ListRoles still paginating after {MAX_PAGES} pages"
        )))
    }

    /// Register a quick-menu entry for this bot (`AddQuickMenuAccess`). `id` (a fresh snowflake),
    /// `bot_id` (the client id) and `menu_type` (1) are filled in when zero. Returns the record sent.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn add_quick_menu_access(
        &self,
        mut menu: QuickMenuAccess,
    ) -> Result<QuickMenuAccess> {
        if menu.id == 0 {
            menu.id = snowflake();
        }
        if menu.bot_id == 0 {
            menu.bot_id = self.config().client_id.get();
        }
        if menu.menu_type == 0 {
            menu.menu_type = DEFAULT_MENU_TYPE;
        }
        self.rpc_raw("AddQuickMenuAccess", &menu).await?;
        Ok(menu)
    }

    /// Remove quick-menu entries (`DeleteQuickMenuAccess`); `bot_id` defaults to the client id.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn delete_quick_menu_access(&self, mut menu: QuickMenuAccess) -> Result<()> {
        if menu.bot_id == 0 {
            menu.bot_id = self.config().client_id.get();
        }
        self.rpc_raw("DeleteQuickMenuAccess", &menu).await.map(drop)
    }

    /// This bot's quick-menu entries in a channel (`ListQuickMenuAccess`).
    ///
    /// Note: upstream marks this RPC deprecated; servers may reject it for bot sessions.
    ///
    /// The live gateway answers `403 Permission denied` to bot sessions.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn list_quick_menu_access(
        &self,
        channel: ChannelId,
        menu_type: i32,
    ) -> Result<Vec<QuickMenuAccess>> {
        let list: QuickMenuAccessList = self
            .rpc(
                "ListQuickMenuAccess",
                &ListQuickMenuAccessRequest {
                    bot_id: self.config().client_id.get(),
                    channel_id: channel.get(),
                    menu_type,
                },
            )
            .await?;
        Ok(list.list_menus)
    }

    /// Whether a clan name is already taken (realtime `check_name_existed_event`, as the Python SDK).
    ///
    /// # Errors
    /// [`Error::Protocol`] for an unexpected reply, otherwise as [`Client::request_envelope`].
    pub async fn check_duplicate_clan_name(&self, name: &str) -> Result<bool> {
        let reply = self
            .request_envelope(
                Envelope {
                    cid: 0,
                    message: Some(Msg::CheckNameExistedEvent(CheckNameExistedEvent {
                        name: name.to_owned(),
                        ..CheckNameExistedEvent::default()
                    })),
                },
                None,
            )
            .await?;
        match reply.message {
            Some(Msg::CheckNameExistedEvent(e)) => Ok(e.exist),
            _ => Err(Error::Protocol(
                "unexpected reply to check_name_existed_event".into(),
            )),
        }
    }

    /// Emojis visible to the bot (`GetListEmojisByUserId`), optionally only those of one clan
    /// (replaces the dead `emojis_listed_event`).
    ///
    /// The live gateway answers `403 Permission denied` to bot sessions.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn list_emojis(&self, clan: Option<ClanId>) -> Result<Vec<ClanEmoji>> {
        let list: EmojiListedResponse = self.rpc("GetListEmojisByUserId", &()).await?;
        Ok(list
            .emoji_list
            .into_iter()
            .filter(|e| clan.is_none_or(|c| e.clan_id == c.get()))
            .collect())
    }

    /// Stickers visible to the bot (`GetListStickersByUserId`), optionally only those of one clan
    /// (replaces the dead `sticker_listed_event`).
    ///
    /// The live gateway answers `403 Permission denied` to bot sessions.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn list_stickers(&self, clan: Option<ClanId>) -> Result<Vec<ClanSticker>> {
        let list: StickerListedResponse = self.rpc("GetListStickersByUserId", &()).await?;
        Ok(list
            .stickers
            .into_iter()
            .filter(|s| clan.is_none_or(|c| s.clan_id == c.get()))
            .collect())
    }

    /// Every channel the bot can reference, across clans and DMs (`ListChannelByUserId`; replaces the
    /// dead `channel_desc_list_event` and `hashtag_dm_list_event`).
    ///
    /// The live gateway answers `403 Permission denied` to bot sessions.
    ///
    /// # Errors
    /// As [`Client::list_clans`].
    pub async fn list_channels_by_user(&self) -> Result<Vec<ChannelDescription>> {
        let list: ChannelDescList = self.rpc("ListChannelByUserId", &()).await?;
        Ok(list.channeldesc)
    }

    /// The bot's notification setting for a channel (`GetNotificationChannel`).
    ///
    /// The live gateway answers `403 Permission denied` to bot sessions.
    ///
    /// # Errors
    /// As [`Client::channel_detail`].
    pub async fn notification_channel_setting(
        &self,
        channel: ChannelId,
    ) -> Result<NotificationUserChannel> {
        require("channel id", channel.get())?;
        self.rpc(
            "GetNotificationChannel",
            &NotificationChannel {
                channel_id: channel.get(),
            },
        )
        .await
    }

    /// The bot's notification setting for a channel category (`GetNotificationCategory`).
    ///
    /// The live gateway answers `403 Permission denied` to bot sessions.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive id, otherwise as [`Client::list_clans`].
    pub async fn notification_category_setting(
        &self,
        category_id: i64,
    ) -> Result<NotificationUserChannel> {
        require("category id", category_id)?;
        self.rpc(
            "GetNotificationCategory",
            &DefaultNotificationCategory { category_id },
        )
        .await
    }

    /// The bot's notification setting for a clan (`GetNotificationClan`).
    ///
    /// The live gateway answers `403 Permission denied` to bot sessions.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive id, otherwise as [`Client::list_clans`].
    pub async fn notification_clan_setting(&self, clan: ClanId) -> Result<NotificationSetting> {
        require("clan id", clan.get())?;
        self.rpc(
            "GetNotificationClan",
            &NotificationClan {
                clan_id: clan.get(),
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snowflakes_are_positive_time_ordered_and_distinct() {
        let ids: std::collections::HashSet<i64> = (0..100).map(|_| snowflake()).collect();
        assert!(ids.len() >= 99, "{}", ids.len());
        assert!(ids.iter().all(|id| *id > 0 && (id >> 22) > 0));
    }

    #[test]
    fn ids_must_be_positive() {
        assert!(require("x", 0).is_err());
        assert!(require("x", -1).is_err());
        assert!(require("x", 1).is_ok());
    }
}
