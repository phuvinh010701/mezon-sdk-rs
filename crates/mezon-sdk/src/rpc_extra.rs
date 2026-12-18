//! RPCs of the TypeScript `MezonClientCore` that complete the typed surface of [`crate::rpc`]: polls,
//! stream playback and CDN signatures (all `/mezon.api.Mezon/*` over the realtime socket).
//!
//! Like every RPC these need an established connection ([`Client::connect`]).

use mezon_protocol::api::{
    ClosePollRequest, CreatePollRequest, CreatePollResponse, GenerateCdnSignatureRequest,
    GenerateCdnSignatureResponse, GetPollRequest, GetPollResponse, GetStreamPlaybackRequest,
    GetStreamPlaybackResponse,
};

use crate::client::Client;
use crate::error::{Error, Result};
use crate::id::{ChannelId, MessageId};
use crate::rpc::require;

/// Identifies a poll for [`Client::get_poll`] and [`Client::close_poll`].
fn poll_ids(poll_id: i64, message_id: MessageId, channel: ChannelId) -> Result<(i64, i64, i64)> {
    require("poll id", poll_id)?;
    require("message id", message_id.get())?;
    require("channel id", channel.get())?;
    Ok((poll_id, message_id.get(), channel.get()))
}

impl Client {
    /// Create a poll in a channel (`CreatePoll`). The server posts the poll message and returns it.
    ///
    /// ```no_run
    /// use mezon_sdk::protocol::api::{CreatePollRequest, PollType};
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let poll = client
    ///     .create_poll(&CreatePollRequest {
    ///         clan_id: 1,
    ///         channel_id: 2,
    ///         question: "Lunch?".into(),
    ///         answers: vec!["Pho".into(), "Bun cha".into()],
    ///         expire_hours: 24,
    ///         r#type: PollType::Single as i32,
    ///     })
    ///     .await?;
    /// println!("poll {} in message {}", poll.poll_id, poll.message_id);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive channel id, an empty question or no answers;
    /// otherwise as [`Client::list_clans`].
    pub async fn create_poll(&self, request: &CreatePollRequest) -> Result<CreatePollResponse> {
        require("channel id", request.channel_id)?;
        if request.question.trim().is_empty() {
            return Err(Error::InvalidInput(
                "poll question must not be empty".into(),
            ));
        }
        if request.answers.is_empty() {
            return Err(Error::InvalidInput(
                "a poll needs at least one answer".into(),
            ));
        }
        self.rpc("CreatePoll", request).await
    }

    /// Details and current results of a poll (`GetPoll`).
    ///
    /// ```no_run
    /// use mezon_sdk::{ChannelId, MessageId};
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let poll = client.get_poll(7, MessageId(8), ChannelId(9)).await?;
    /// println!("{} votes", poll.total_votes);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive id, otherwise as [`Client::list_clans`].
    pub async fn get_poll(
        &self,
        poll_id: i64,
        message_id: MessageId,
        channel: ChannelId,
    ) -> Result<GetPollResponse> {
        let (poll_id, message_id, channel_id) = poll_ids(poll_id, message_id, channel)?;
        self.rpc(
            "GetPoll",
            &GetPollRequest {
                poll_id,
                message_id,
                channel_id,
            },
        )
        .await
    }

    /// Close a poll (`ClosePoll`; only its creator may).
    ///
    /// ```no_run
    /// use mezon_sdk::{ChannelId, MessageId};
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// client.close_poll(7, MessageId(8), ChannelId(9)).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// As [`Client::get_poll`].
    pub async fn close_poll(
        &self,
        poll_id: i64,
        message_id: MessageId,
        channel: ChannelId,
    ) -> Result<()> {
        let (poll_id, message_id, channel_id) = poll_ids(poll_id, message_id, channel)?;
        self.rpc_raw(
            "ClosePoll",
            &ClosePollRequest {
                poll_id,
                message_id,
                channel_id,
            },
        )
        .await
        .map(drop)
    }

    /// Where to publish to (`publish = true`, WHIP) or watch a stream channel (`GetStreamPlayback`).
    ///
    /// ```no_run
    /// use mezon_sdk::ChannelId;
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let p = client.stream_playback(ChannelId(5), false).await?;
    /// println!("watch at {}", if p.whep_url.is_empty() { &p.hls_url } else { &p.whep_url });
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive id, otherwise as [`Client::list_clans`].
    pub async fn stream_playback(
        &self,
        channel: ChannelId,
        publish: bool,
    ) -> Result<GetStreamPlaybackResponse> {
        require("channel id", channel.get())?;
        self.rpc(
            "GetStreamPlayback",
            &GetStreamPlaybackRequest {
                channel_id: channel.get(),
                publish,
            },
        )
        .await
    }

    /// A CDN signature for a channel's files (`GenerateCDNSignature`).
    ///
    /// ```no_run
    /// use mezon_sdk::ChannelId;
    ///
    /// # async fn demo(client: mezon_sdk::Client) -> mezon_sdk::Result<()> {
    /// let signature = client.cdn_signature(ChannelId(5)).await?;
    /// # let _ = signature; Ok(()) }
    /// ```
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for a non-positive id, otherwise as [`Client::list_clans`].
    pub async fn cdn_signature(&self, channel: ChannelId) -> Result<String> {
        require("channel id", channel.get())?;
        let resp: GenerateCdnSignatureResponse = self
            .rpc(
                "GenerateCDNSignature",
                &GenerateCdnSignatureRequest {
                    channel_id: channel.get(),
                },
            )
            .await?;
        Ok(resp.signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_ids_must_be_positive() {
        assert!(poll_ids(1, MessageId(2), ChannelId(3)).is_ok());
        assert!(poll_ids(0, MessageId(2), ChannelId(3)).is_err());
        assert!(poll_ids(1, MessageId(0), ChannelId(3)).is_err());
        assert!(poll_ids(1, MessageId(2), ChannelId(-1)).is_err());
    }
}
