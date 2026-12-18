//! [`Clan`]: a clan description plus clan-scoped operations.

use mezon_protocol::api::{
    ClanDesc, ClanEmoji, ClanSticker, Role, RoleListEventResponse, UpdateRoleRequest,
    VoiceChannelUser,
};
use mezon_protocol::rtapi::ClanUpdatedEvent;

use super::Channel;
use crate::client::Client;
use crate::error::Result;
use crate::id::{ChannelId, ClanId};
use crate::message::ChannelType;
use crate::rpc::ChannelQuery;

/// A clan (server) the bot belongs to.
///
/// ```
/// use mezon_sdk::ClanId;
/// use mezon_sdk::protocol::api::ClanDesc;
/// use mezon_sdk::structures::Clan;
///
/// let clan = Clan::from_desc(ClanDesc { clan_id: 5, clan_name: "Rust".into(), ..Default::default() });
/// assert_eq!((clan.id(), clan.name()), (ClanId(5), "Rust"));
/// assert_eq!(clan.welcome_channel_id(), None);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Clan {
    desc: ClanDesc,
}

impl From<ClanDesc> for Clan {
    fn from(desc: ClanDesc) -> Self {
        Self { desc }
    }
}

impl Clan {
    /// Wraps a clan description.
    #[must_use]
    pub fn from_desc(desc: ClanDesc) -> Self {
        Self { desc }
    }

    /// Clan id.
    #[must_use]
    pub fn id(&self) -> ClanId {
        ClanId(self.desc.clan_id)
    }

    /// Clan name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.desc.clan_name
    }

    /// The welcome channel, if set.
    #[must_use]
    pub fn welcome_channel_id(&self) -> Option<ChannelId> {
        (self.desc.welcome_channel_id != 0).then_some(ChannelId(self.desc.welcome_channel_id))
    }

    /// The protocol description.
    #[must_use]
    pub fn desc(&self) -> &ClanDesc {
        &self.desc
    }

    /// Unwraps the protocol description.
    #[must_use]
    pub fn into_desc(self) -> ClanDesc {
        self.desc
    }

    /// Applies a `clan_updated_event` for this clan (ignored for another clan). An empty name in the
    /// event keeps the current one.
    pub fn apply_update(&mut self, e: &ClanUpdatedEvent) {
        if e.clan_id != self.desc.clan_id {
            return;
        }
        let d = &mut self.desc;
        if !e.clan_name.is_empty() {
            d.clan_name.clone_from(&e.clan_name);
        }
        d.logo.clone_from(&e.logo);
        d.banner.clone_from(&e.banner);
        d.status = e.status;
        d.is_onboarding = e.is_onboarding;
        d.welcome_channel_id = e.welcome_channel_id;
        d.onboarding_banner.clone_from(&e.onboarding_banner);
        d.community_banner.clone_from(&e.community_banner);
        d.is_community = e.is_community;
        d.about.clone_from(&e.about);
        d.description.clone_from(&e.description);
        d.prevent_anonymous = e.prevent_anonymous;
        d.hashtags.clone_from(&e.hashtags);
        d.short_url.clone_from(&e.short_url);
        d.pro_plan = e.pro_plan;
        d.join_mode = e.join_mode;
        d.frame = e.frame;
        d.direct_voice_access = e.direct_voice_access;
    }

    /// Joins the clan so its events are delivered.
    ///
    /// # Errors
    /// As [`Client::join_clan`].
    pub async fn join(&self, client: &Client) -> Result<()> {
        client.join_clan(self.id()).await
    }

    /// The clan's text channels (`ListChannelDescs` with type `CHANNEL`; TS `Clan.loadChannels`).
    /// Always asks the server; [`Cache::clan_channels`](crate::cache::Cache::clan_channels) loads once
    /// and caches.
    ///
    /// # Errors
    /// As [`Client::list_channels`].
    #[doc(alias = "load_channels")]
    pub async fn text_channels(&self, client: &Client) -> Result<Vec<Channel>> {
        let query = ChannelQuery::clan(self.id()).channel_type(ChannelType::Channel);
        Ok(client
            .list_channels(query)
            .await?
            .into_iter()
            .filter(|d| d.channel_id != 0)
            .map(Channel::from_desc)
            .collect())
    }

    /// Every role of the clan.
    ///
    /// # Errors
    /// As [`Client::list_roles`].
    pub async fn roles(&self, client: &Client) -> Result<Vec<Role>> {
        client.list_roles(self.id()).await
    }

    /// One page of the clan's roles (TS `Clan.listRoles(limit, state, cursor)`).
    ///
    /// # Errors
    /// As [`Client::list_roles_page`].
    pub async fn roles_page(
        &self,
        client: &Client,
        limit: i32,
        cursor: &str,
    ) -> Result<RoleListEventResponse> {
        client.list_roles_page(self.id(), limit, cursor).await
    }

    /// Updates a role of this clan (`clan_id` is set for you).
    ///
    /// # Errors
    /// As [`Client::update_role`].
    pub async fn update_role(&self, client: &Client, mut request: UpdateRoleRequest) -> Result<()> {
        request.clan_id = self.desc.clan_id;
        client.update_role(&request).await
    }

    /// Users in the clan's voice channels (`limit` in `1..=500`; TS `Clan.listChannelVoiceUsers`
    /// defaults to 500).
    ///
    /// # Errors
    /// As [`Client::list_channel_voice_users`].
    #[doc(alias = "list_channel_voice_users")]
    pub async fn voice_users(&self, client: &Client, limit: u32) -> Result<Vec<VoiceChannelUser>> {
        client
            .list_channel_voice_users(self.id(), None, limit)
            .await
    }

    /// The clan's emojis. The live gateway answers `403` to bot sessions.
    ///
    /// # Errors
    /// As [`Client::list_emojis`].
    pub async fn emojis(&self, client: &Client) -> Result<Vec<ClanEmoji>> {
        client.list_emojis(Some(self.id())).await
    }

    /// The clan's stickers. The live gateway answers `403` to bot sessions.
    ///
    /// # Errors
    /// As [`Client::list_stickers`].
    pub async fn stickers(&self, client: &Client) -> Result<Vec<ClanSticker>> {
        client.list_stickers(Some(self.id())).await
    }
}
