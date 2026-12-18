//! AI-agent SSE payloads (docs/research/sse-voice.md section 1.4) and lifecycle notifications.

use std::time::Duration;

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};

/// SSE `event_type` of a started agent session.
pub const ROOM_STARTED: &str = "room_started";
/// SSE `event_type` of an ended agent session.
pub const ROOM_ENDED: &str = "room_ended";
/// SSE `event_type` emitted when a room summary is ready.
pub const ROOM_SUMMARY_DONE: &str = "room_summary_done";

/// The room an agent event refers to.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RoomInfo {
    /// Room id (numbers are accepted and kept in decimal form).
    #[serde(default, deserialize_with = "string_or_number")]
    pub room_id: String,
    /// Room name.
    #[serde(default, deserialize_with = "string_or_number")]
    pub room_name: String,
}

/// Payload of the `room_started`, `room_ended` and `room_summary_done` SSE events.
///
/// Unknown fields are ignored. `event_id`, `event_type` and `room` are required; a missing or
/// null `metadata` becomes an empty map and a missing `timestamp` an empty string.
///
/// ```
/// use mezon_sdk::agent::RoomMetadataEvent;
///
/// let ev: RoomMetadataEvent = serde_json::from_str(
///     r#"{"event_id":"e1","event_type":"room_started","timestamp":"2026-12-18T02:00:00Z",
///         "room":{"room_id":"r1","room_name":"standup"},"extra":true}"#,
/// )?;
/// assert_eq!(ev.room.room_name, "standup");
/// assert!(ev.metadata.is_empty());
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RoomMetadataEvent {
    /// Server-assigned event id.
    #[serde(deserialize_with = "string_or_number")]
    pub event_id: String,
    /// Wire event type (e.g. [`ROOM_STARTED`]).
    pub event_type: String,
    /// Event time as sent by the server (ISO-8601 by observation; kept verbatim).
    #[serde(default, deserialize_with = "string_or_number")]
    pub timestamp: String,
    /// The room.
    pub room: RoomInfo,
    /// Free-form metadata.
    #[serde(default, deserialize_with = "map_or_null")]
    pub metadata: Map<String, Value>,
}

/// Connection lifecycle of the agent SSE stream (TS `SSEEvents`, minus `sse_message`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SseLifecycle {
    /// The stream is open (HTTP 200, `text/event-stream`).
    Open,
    /// The stream opened again after at least one failure; followed by [`SseLifecycle::Open`].
    Reconnected,
    /// A reconnect is scheduled.
    Reconnecting {
        /// 1-based attempt number.
        attempt: u32,
        /// Configured attempt limit (`0` = unlimited).
        max_attempts: u32,
        /// Delay before the attempt, jitter included.
        delay: Duration,
    },
    /// The connection failed or ended. The message never contains the API key.
    Error {
        /// Human-readable, redacted description.
        message: String,
        /// HTTP status when the server answered with a non-success status.
        status: Option<u16>,
    },
    /// The stream was closed: stopped by the caller or out of reconnect attempts.
    Closed,
}

/// An event from the AI-agent SSE stream.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AgentEvent {
    /// `room_started` (TS `onAIAgentSessionStarted`).
    SessionStarted(RoomMetadataEvent),
    /// `room_ended` (TS `onAIAgentSessionEnded`).
    SessionEnded(RoomMetadataEvent),
    /// `room_summary_done` (TS `onAIAgentSessionSummaryDone`).
    SessionSummaryDone(RoomMetadataEvent),
    /// Connection lifecycle notification.
    Lifecycle(SseLifecycle),
}

impl AgentEvent {
    /// Decode the `data` of a default SSE message.
    ///
    /// Returns `Ok(None)` when there is no `event_type` or it is not one of the three agent
    /// events, and [`Error::Protocol`] for invalid JSON or a payload that fails validation.
    ///
    /// ```
    /// use mezon_sdk::agent::AgentEvent;
    ///
    /// let data = r#"{"event_id":"1","event_type":"room_ended","timestamp":"t","room":{"room_id":"r","room_name":"n"}}"#;
    /// assert!(matches!(AgentEvent::from_sse_data(data)?, Some(AgentEvent::SessionEnded(_))));
    /// assert_eq!(AgentEvent::from_sse_data(r#"{"event_type":"other"}"#)?, None);
    /// assert!(AgentEvent::from_sse_data("not json").is_err());
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    pub fn from_sse_data(data: &str) -> Result<Option<Self>> {
        let value: Value = serde_json::from_str(data)
            .map_err(|e| Error::Protocol(format!("agent event is not JSON: {e}")))?;
        let wrap: fn(RoomMetadataEvent) -> Self =
            match value.get("event_type").and_then(Value::as_str) {
                Some(ROOM_STARTED) => Self::SessionStarted,
                Some(ROOM_ENDED) => Self::SessionEnded,
                Some(ROOM_SUMMARY_DONE) => Self::SessionSummaryDone,
                _ => return Ok(None),
            };
        let payload = RoomMetadataEvent::deserialize(value)
            .map_err(|e| Error::Protocol(format!("invalid agent event: {e}")))?;
        Ok(Some(wrap(payload)))
    }

    /// The room payload, for the three session events.
    ///
    /// ```
    /// use mezon_sdk::agent::{AgentEvent, SseLifecycle};
    /// assert!(AgentEvent::Lifecycle(SseLifecycle::Open).room_event().is_none());
    /// ```
    #[must_use]
    pub fn room_event(&self) -> Option<&RoomMetadataEvent> {
        match self {
            Self::SessionStarted(e) | Self::SessionEnded(e) | Self::SessionSummaryDone(e) => {
                Some(e)
            }
            Self::Lifecycle(_) => None,
        }
    }
}

fn string_or_number<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    match Value::deserialize(d)? {
        Value::String(s) => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        Value::Null => Ok(String::new()),
        other => Err(de::Error::custom(format!(
            "expected a string or number, got {other}"
        ))),
    }
}

fn map_or_null<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Map<String, Value>, D::Error> {
    Ok(Option::<Map<String, Value>>::deserialize(d)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"{"event_id":"ev-1","event_type":"room_started","timestamp":"2026-12-18T01:02:03.456Z",
        "room":{"room_id":"42","room_name":"daily"},"metadata":{"k":[1,2]},"unknown":{"x":1}}"#;

    #[test]
    fn routes_the_three_event_types() {
        let Some(AgentEvent::SessionStarted(e)) = AgentEvent::from_sse_data(FULL).unwrap() else {
            panic!("wrong variant")
        };
        assert_eq!(e.event_id, "ev-1");
        assert_eq!(e.timestamp, "2026-12-18T01:02:03.456Z");
        assert_eq!(
            e.room,
            RoomInfo {
                room_id: "42".into(),
                room_name: "daily".into()
            }
        );
        assert_eq!(e.metadata["k"], serde_json::json!([1, 2]));
        for (t, want) in [("room_ended", 1), ("room_summary_done", 2)] {
            let data = FULL.replace("room_started", t);
            let got = AgentEvent::from_sse_data(&data).unwrap().unwrap();
            let idx = match got {
                AgentEvent::SessionEnded(_) => 1,
                AgentEvent::SessionSummaryDone(_) => 2,
                _ => 0,
            };
            assert_eq!(idx, want, "{t}");
            assert_eq!(got.room_event().unwrap().event_type, t);
        }
    }

    #[test]
    fn unknown_or_missing_event_type_is_dropped() {
        assert_eq!(
            AgentEvent::from_sse_data(r#"{"connection_id":"c1"}"#).unwrap(),
            None
        );
        assert_eq!(
            AgentEvent::from_sse_data(r#"{"event_type":"session_started"}"#).unwrap(),
            None
        );
        assert_eq!(
            AgentEvent::from_sse_data(r#"{"event_type":5}"#).unwrap(),
            None
        );
        assert_eq!(AgentEvent::from_sse_data("[]").unwrap(), None);
    }

    #[test]
    fn invalid_payloads_are_protocol_errors() {
        assert!(matches!(
            AgentEvent::from_sse_data("{"),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            AgentEvent::from_sse_data(r#"{"event_type":"room_started","event_id":"1"}"#),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn lenient_fields() {
        let data =
            r#"{"event_id":7,"event_type":"room_ended","room":{"room_id":9},"metadata":null}"#;
        let ev = AgentEvent::from_sse_data(data).unwrap().unwrap();
        let e = ev.room_event().unwrap();
        assert_eq!(e.event_id, "7");
        assert_eq!(e.room.room_id, "9");
        assert_eq!(e.room.room_name, "");
        assert_eq!(e.timestamp, "");
        assert!(e.metadata.is_empty());
    }
}
