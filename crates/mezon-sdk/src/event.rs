//! Events delivered to subscribers. Payloads are the protocol (prost) types, shared via `Arc`.
//!
//! Delivery uses a bounded `tokio::sync::broadcast` buffer (ADR-0007): a subscriber that falls behind
//! loses the oldest events and receives [`Event::Lagged`]; the socket reader is never blocked.
//!
//! The typed variants below are the server-pushed events the reference SDKs dispatch (the full set of
//! envelope fields is larger; anything else arrives as [`Event::Other`]).

use std::sync::Arc;
use std::time::Duration;

use mezon_protocol::rtapi::Envelope;
use mezon_protocol::rtapi::envelope::Message as Msg;
use tokio::sync::broadcast;

/// A realtime event or connection lifecycle notification.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Event {
    /// The connection is established. `reconnect` is true for every connection after the first.
    Connected {
        /// Whether this is a re-connection.
        reconnect: bool,
    },
    /// The connection was lost; reconnecting after `delay` (attempt counts from 1).
    Reconnecting {
        /// Consecutive failed attempts so far.
        attempt: u32,
        /// Delay before the next attempt.
        delay: Duration,
    },
    /// The connection is closed and will not be re-established.
    Closed,
    /// This subscriber missed `skipped` events because it was too slow.
    Lagged {
        /// Number of dropped events.
        skipped: u64,
    },
    /// An event from the AI-agent server-sent-event stream.
    Agent(crate::agent::AgentEvent),
    /// `voice_started_event` (envelope field 29).
    VoiceStartedEvent(Arc<mezon_protocol::rtapi::VoiceStartedEvent>),
    /// `voice_ended_event` (envelope field 30).
    VoiceEndedEvent(Arc<mezon_protocol::rtapi::VoiceEndedEvent>),
    /// `voice_joined_event` (envelope field 27).
    VoiceJoinedEvent(Arc<mezon_protocol::rtapi::VoiceJoinedEvent>),
    /// `voice_leaved_event` (envelope field 28).
    VoiceLeavedEvent(Arc<mezon_protocol::rtapi::VoiceLeavedEvent>),
    /// `channel_created_event` (envelope field 31).
    ChannelCreatedEvent(Arc<mezon_protocol::rtapi::ChannelCreatedEvent>),
    /// `channel_deleted_event` (envelope field 32).
    ChannelDeletedEvent(Arc<mezon_protocol::rtapi::ChannelDeletedEvent>),
    /// `channel_updated_event` (envelope field 33).
    ChannelUpdatedEvent(Arc<mezon_protocol::rtapi::ChannelUpdatedEvent>),
    /// `channel_archive_event` (envelope field 97).
    ChannelArchiveEvent(Arc<mezon_protocol::rtapi::ChannelArchiveEvent>),
    /// `clan_profile_updated_event` (envelope field 40).
    ClanProfileUpdatedEvent(Arc<mezon_protocol::rtapi::ClanProfileUpdatedEvent>),
    /// `clan_updated_event` (envelope field 39).
    ClanUpdatedEvent(Arc<mezon_protocol::rtapi::ClanUpdatedEvent>),
    /// `status_presence_event` (envelope field 17).
    StatusPresenceEvent(Arc<mezon_protocol::rtapi::StatusPresenceEvent>),
    /// `stream_presence_event` (envelope field 21).
    StreamPresenceEvent(Arc<mezon_protocol::rtapi::StreamPresenceEvent>),
    /// `stream_data` (envelope field 20).
    StreamData(Arc<mezon_protocol::rtapi::StreamData>),
    /// `channel_message` (envelope field 6).
    ChannelMessage(Arc<mezon_protocol::api::ChannelMessage>),
    /// `message_typing_event` (envelope field 24).
    MessageTypingEvent(Arc<mezon_protocol::rtapi::MessageTypingEvent>),
    /// `message_reaction_event` (envelope field 26).
    MessageReactionEvent(Arc<mezon_protocol::api::MessageReaction>),
    /// `channel_presence_event` (envelope field 11).
    ChannelPresenceEvent(Arc<mezon_protocol::rtapi::ChannelPresenceEvent>),
    /// `last_pin_message_event` (envelope field 34).
    LastPinMessageEvent(Arc<mezon_protocol::rtapi::LastPinMessageEvent>),
    /// `custom_status_event` (envelope field 35).
    CustomStatusEvent(Arc<mezon_protocol::rtapi::CustomStatusEvent>),
    /// `user_channel_added_event` (envelope field 36).
    UserChannelAddedEvent(Arc<mezon_protocol::rtapi::UserChannelAdded>),
    /// `add_clan_user_event` (envelope field 43).
    AddClanUserEvent(Arc<mezon_protocol::rtapi::AddClanUserEvent>),
    /// `user_profile_updated_event` (envelope field 42).
    UserProfileUpdatedEvent(Arc<mezon_protocol::rtapi::UserProfileUpdatedEvent>),
    /// `user_channel_removed_event` (envelope field 37).
    UserChannelRemovedEvent(Arc<mezon_protocol::rtapi::UserChannelRemoved>),
    /// `user_clan_removed_event` (envelope field 38).
    UserClanRemovedEvent(Arc<mezon_protocol::rtapi::UserClanRemoved>),
    /// `role_event` (envelope field 51).
    RoleEvent(Arc<mezon_protocol::rtapi::RoleEvent>),
    /// `give_coffee_event` (envelope field 47).
    GiveCoffeeEvent(Arc<mezon_protocol::api::GiveCoffeeEvent>),
    /// `role_assign_event` (envelope field 45).
    RoleAssignEvent(Arc<mezon_protocol::rtapi::RoleAssignedEvent>),
    /// `token_sent_event` (envelope field 59).
    TokenSentEvent(Arc<mezon_protocol::api::TokenSentEvent>),
    /// `clan_event_created` (envelope field 44).
    ClanEventCreated(Arc<mezon_protocol::api::CreateEventRequest>),
    /// A component was used. Besides button clicks, the live gateway was observed to deliver a dropdown
    /// pick this way: `button_id` is the component id and `extra_data` the chosen value.
    ///
    /// `message_button_clicked` (envelope field 60).
    MessageButtonClicked(Arc<mezon_protocol::rtapi::MessageButtonClicked>),
    /// `streaming_joined_event` (envelope field 53).
    StreamingJoinedEvent(Arc<mezon_protocol::rtapi::StreamingJoinedEvent>),
    /// `streaming_leaved_event` (envelope field 54).
    StreamingLeavedEvent(Arc<mezon_protocol::rtapi::StreamingLeavedEvent>),
    /// `dropdown_box_selected` (envelope field 64).
    DropdownBoxSelected(Arc<mezon_protocol::rtapi::DropdownBoxSelected>),
    /// `webrtc_signaling_fwd` (envelope field 62).
    WebrtcSignalingFwd(Arc<mezon_protocol::rtapi::WebrtcSignalingFwd>),
    /// `notifications` (envelope field 13).
    Notifications(Arc<mezon_protocol::rtapi::Notifications>),
    /// `quick_menu_event` (envelope field 84).
    QuickMenuEvent(Arc<mezon_protocol::rtapi::QuickMenuDataEvent>),
    /// `aiagent_enabled_event` (envelope field 94).
    AiagentEnabledEvent(Arc<mezon_protocol::rtapi::AiAgentEnabledEvent>),
    /// `friend_state_updated` (envelope field 107).
    FriendStateUpdated(Arc<mezon_protocol::rtapi::FriendStateUpdated>),
    /// `voice_join_waiting_event` (envelope field 108).
    VoiceJoinWaitingEvent(Arc<mezon_protocol::rtapi::VoiceJoinWaitingEvent>),
    /// `voice_join_reviewed_event` (envelope field 109).
    VoiceJoinReviewedEvent(Arc<mezon_protocol::rtapi::VoiceJoinReviewedEvent>),
    /// `user_decoration_updated_event` (envelope field 110).
    UserDecorationUpdatedEvent(Arc<mezon_protocol::rtapi::UserDecorationUpdatedEvent>),
    /// `clan_badges_updated_event` (envelope field 111).
    ClanBadgesUpdatedEvent(Arc<mezon_protocol::api::ClanBadgeSet>),
    /// `quick_reaction_setting_event` (envelope field 113).
    QuickReactionSettingEvent(Arc<mezon_protocol::api::QuickReactionSetting>),
    /// A server-pushed envelope without a dedicated variant (or a response nobody was waiting for).
    Other(Arc<Envelope>),
}

impl Event {
    /// Classify a server-pushed envelope.
    pub(crate) fn from_envelope(env: Envelope) -> Self {
        match env.message {
            Some(Msg::VoiceStartedEvent(p)) => Event::VoiceStartedEvent(Arc::new(p)),
            Some(Msg::VoiceEndedEvent(p)) => Event::VoiceEndedEvent(Arc::new(p)),
            Some(Msg::VoiceJoinedEvent(p)) => Event::VoiceJoinedEvent(Arc::new(p)),
            Some(Msg::VoiceLeavedEvent(p)) => Event::VoiceLeavedEvent(Arc::new(p)),
            Some(Msg::ChannelCreatedEvent(p)) => Event::ChannelCreatedEvent(Arc::new(p)),
            Some(Msg::ChannelDeletedEvent(p)) => Event::ChannelDeletedEvent(Arc::new(p)),
            Some(Msg::ChannelUpdatedEvent(p)) => Event::ChannelUpdatedEvent(Arc::new(p)),
            Some(Msg::ChannelArchiveEvent(p)) => Event::ChannelArchiveEvent(Arc::new(p)),
            Some(Msg::ClanProfileUpdatedEvent(p)) => Event::ClanProfileUpdatedEvent(Arc::new(p)),
            Some(Msg::ClanUpdatedEvent(p)) => Event::ClanUpdatedEvent(Arc::new(p)),
            Some(Msg::StatusPresenceEvent(p)) => Event::StatusPresenceEvent(Arc::new(p)),
            Some(Msg::StreamPresenceEvent(p)) => Event::StreamPresenceEvent(Arc::new(p)),
            Some(Msg::StreamData(p)) => Event::StreamData(Arc::new(p)),
            Some(Msg::ChannelMessage(p)) => Event::ChannelMessage(Arc::new(p)),
            Some(Msg::MessageTypingEvent(p)) => Event::MessageTypingEvent(Arc::new(p)),
            Some(Msg::MessageReactionEvent(p)) => Event::MessageReactionEvent(Arc::new(p)),
            Some(Msg::ChannelPresenceEvent(p)) => Event::ChannelPresenceEvent(Arc::new(p)),
            Some(Msg::LastPinMessageEvent(p)) => Event::LastPinMessageEvent(Arc::new(p)),
            Some(Msg::CustomStatusEvent(p)) => Event::CustomStatusEvent(Arc::new(p)),
            Some(Msg::UserChannelAddedEvent(p)) => Event::UserChannelAddedEvent(Arc::new(p)),
            Some(Msg::AddClanUserEvent(p)) => Event::AddClanUserEvent(Arc::new(p)),
            Some(Msg::UserProfileUpdatedEvent(p)) => Event::UserProfileUpdatedEvent(Arc::new(p)),
            Some(Msg::UserChannelRemovedEvent(p)) => Event::UserChannelRemovedEvent(Arc::new(p)),
            Some(Msg::UserClanRemovedEvent(p)) => Event::UserClanRemovedEvent(Arc::new(p)),
            Some(Msg::RoleEvent(p)) => Event::RoleEvent(Arc::new(p)),
            Some(Msg::GiveCoffeeEvent(p)) => Event::GiveCoffeeEvent(Arc::new(p)),
            Some(Msg::RoleAssignEvent(p)) => Event::RoleAssignEvent(Arc::new(p)),
            Some(Msg::TokenSentEvent(p)) => Event::TokenSentEvent(Arc::new(p)),
            Some(Msg::ClanEventCreated(p)) => Event::ClanEventCreated(Arc::new(p)),
            Some(Msg::MessageButtonClicked(p)) => Event::MessageButtonClicked(Arc::new(p)),
            Some(Msg::StreamingJoinedEvent(p)) => Event::StreamingJoinedEvent(Arc::new(p)),
            Some(Msg::StreamingLeavedEvent(p)) => Event::StreamingLeavedEvent(Arc::new(p)),
            Some(Msg::DropdownBoxSelected(p)) => Event::DropdownBoxSelected(Arc::new(p)),
            Some(Msg::WebrtcSignalingFwd(p)) => Event::WebrtcSignalingFwd(Arc::new(p)),
            Some(Msg::Notifications(p)) => Event::Notifications(Arc::new(p)),
            Some(Msg::QuickMenuEvent(p)) => Event::QuickMenuEvent(Arc::new(p)),
            Some(Msg::AiagentEnabledEvent(p)) => Event::AiagentEnabledEvent(Arc::new(p)),
            Some(Msg::FriendStateUpdated(p)) => Event::FriendStateUpdated(Arc::new(p)),
            Some(Msg::VoiceJoinWaitingEvent(p)) => Event::VoiceJoinWaitingEvent(Arc::new(p)),
            Some(Msg::VoiceJoinReviewedEvent(p)) => Event::VoiceJoinReviewedEvent(Arc::new(p)),
            Some(Msg::UserDecorationUpdatedEvent(p)) => {
                Event::UserDecorationUpdatedEvent(Arc::new(p))
            }
            Some(Msg::ClanBadgesUpdatedEvent(p)) => Event::ClanBadgesUpdatedEvent(Arc::new(p)),
            Some(Msg::QuickReactionSettingEvent(p)) => {
                Event::QuickReactionSettingEvent(Arc::new(p))
            }
            message => Event::Other(Arc::new(Envelope {
                cid: env.cid,
                message,
            })),
        }
    }
}

/// An independent stream of events. Create with [`crate::Client::events`].
#[derive(Debug)]
pub struct Events {
    rx: broadcast::Receiver<Event>,
}

impl Events {
    pub(crate) fn new(rx: broadcast::Receiver<Event>) -> Self {
        Self { rx }
    }

    /// The next event, or `None` once the client is gone.
    pub async fn next(&mut self) -> Option<Event> {
        match self.rx.recv().await {
            Ok(ev) => Some(ev),
            Err(broadcast::error::RecvError::Lagged(skipped)) => Some(Event::Lagged { skipped }),
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use mezon_protocol::api::ChannelMessage;

    use super::*;

    #[test]
    fn channel_messages_get_a_typed_variant_and_unknown_fields_fall_back() {
        let m = ChannelMessage {
            message_id: 3,
            channel_id: 4,
            ..Default::default()
        };
        let ev = Event::from_envelope(Envelope {
            cid: 0,
            message: Some(Msg::ChannelMessage(m)),
        });
        assert!(matches!(ev, Event::ChannelMessage(ref p) if p.message_id == 3));

        let ev = Event::from_envelope(Envelope {
            cid: 9,
            message: Some(Msg::Ping(mezon_protocol::rtapi::Ping::default())),
        });
        assert!(matches!(ev, Event::Other(ref e) if e.cid == 9));
        assert!(matches!(
            Event::from_envelope(Envelope::default()),
            Event::Other(_)
        ));
    }
}
