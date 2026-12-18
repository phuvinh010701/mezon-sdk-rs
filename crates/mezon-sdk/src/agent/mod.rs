//! AI-agent events (server-sent events), meet tokens and media playback
//! (docs/research/sse-voice.md).
//!
//! - [`sse`]: a standalone, spec-compliant incremental SSE parser.
//! - [`AgentSseManager`]: the reconnecting SSE client that publishes [`AgentEvent`]s.
//! - [`MeetTokenRequest`] / [`MeetToken`]: `GenerateMeetToken` wire helpers.
//! - [`PlayMediaRequest`]: `playmedia` request body.

mod manager;
mod media;
mod meet;
mod payload;
pub mod sse;

pub use manager::{
    AGENT_SSE_PATH, AgentSseConfig, AgentSseManager, DEFAULT_AGENT_EVENT_URL, SseState,
};
pub(crate) use media::play_media;
pub use media::{DEFAULT_PLAY_MEDIA_URL, PlayMediaRequest};
pub use meet::{
    GENERATE_MEET_TOKEN_API_INDEX, GENERATE_MEET_TOKEN_API_NAME, MeetToken, MeetTokenRequest,
};
pub use payload::{
    AgentEvent, ROOM_ENDED, ROOM_STARTED, ROOM_SUMMARY_DONE, RoomInfo, RoomMetadataEvent,
    SseLifecycle,
};
