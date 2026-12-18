//! `GenerateMeetToken` request/response helpers (docs/research/sse-voice.md section 3).
//!
//! The RPC travels over the realtime socket as an `ApiRequestEvent` (index 165). Two quirks are
//! reproduced from the TS reference: an explicit `current_endpoint_id = 0` is still put on the
//! wire (as the trailing bytes `20 00`), and a response that is not protobuf is a raw JWT.

use bytes::Bytes;
use mezon_protocol::api::{GenerateMeetTokenRequest, GenerateMeetTokenResponse};
use mezon_protocol::rtapi::ApiRequestEvent;
use prost::Message as _;
use secrecy::SecretString;

use crate::error::{Error, Result};
use crate::id::ChannelId;

/// `ApiRequestEvent.api_index` of `GenerateMeetToken` (upstream `ApiNameEnum` position).
pub const GENERATE_MEET_TOKEN_API_INDEX: i32 = 165;
/// `ApiRequestEvent.api_name` of `GenerateMeetToken`.
pub const GENERATE_MEET_TOKEN_API_NAME: &str = "GenerateMeetToken";

/// Parameters of a `GenerateMeetToken` call.
///
/// ```
/// use mezon_sdk::agent::MeetTokenRequest;
///
/// let req = MeetTokenRequest::new(1_i64).room_name("voice-1").current_endpoint_id(0);
/// // An explicit endpoint 0 is kept on the wire as the last two bytes.
/// assert!(req.encode().ends_with(&[0x20, 0x00]));
/// assert!(!MeetTokenRequest::new(1_i64).encode().ends_with(&[0x20, 0x00]));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MeetTokenRequest {
    /// Voice channel.
    pub channel_id: ChannelId,
    /// Room name (omitted when `None`).
    pub room_name: Option<String>,
    /// Opaque participant metadata, e.g. `"bot;"` (omitted when `None`).
    pub metadata: Option<String>,
    /// Endpoint id; `Some(0)` is sent explicitly, `None` is not sent.
    pub current_endpoint_id: Option<i32>,
}

impl MeetTokenRequest {
    /// A request for `channel_id` with every optional field unset.
    #[must_use]
    pub fn new(channel_id: impl Into<ChannelId>) -> Self {
        Self {
            channel_id: channel_id.into(),
            ..Self::default()
        }
    }

    /// Set the room name.
    #[must_use]
    pub fn room_name(mut self, room_name: impl Into<String>) -> Self {
        self.room_name = Some(room_name.into());
        self
    }

    /// Set the participant metadata.
    #[must_use]
    pub fn metadata(mut self, metadata: impl Into<String>) -> Self {
        self.metadata = Some(metadata.into());
        self
    }

    /// Set the endpoint id (`0` included).
    #[must_use]
    pub fn current_endpoint_id(mut self, id: i32) -> Self {
        self.current_endpoint_id = Some(id);
        self
    }

    /// Protobuf body of `GenerateMeetTokenRequest`, presence-aware for field 4.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let msg = GenerateMeetTokenRequest {
            channel_id: self.channel_id.get(),
            room_name: self.room_name.clone().unwrap_or_default(),
            metadata: self.metadata.clone().unwrap_or_default(),
            current_endpoint_id: self.current_endpoint_id.unwrap_or(0),
        };
        let mut body = msg.encode_to_vec();
        if self.current_endpoint_id == Some(0) {
            // proto3 drops a zero int32; the server reads presence (TS api.ts:764-770).
            body.extend_from_slice(&[0x20, 0x00]);
        }
        body
    }

    /// The `ApiRequestEvent` to put in an `Envelope` (`region` left at 0, like TS).
    ///
    /// ```
    /// use mezon_sdk::agent::{MeetTokenRequest, GENERATE_MEET_TOKEN_API_INDEX};
    /// let ev = MeetTokenRequest::new(7_i64).to_api_request_event();
    /// assert_eq!(ev.api_index, GENERATE_MEET_TOKEN_API_INDEX);
    /// assert_eq!(ev.api_name, "GenerateMeetToken");
    /// ```
    #[must_use]
    pub fn to_api_request_event(&self) -> ApiRequestEvent {
        ApiRequestEvent {
            api_index: GENERATE_MEET_TOKEN_API_INDEX,
            api_name: GENERATE_MEET_TOKEN_API_NAME.to_owned(),
            body: Bytes::from(self.encode()),
            region: 0,
        }
    }
}

/// SFU access granted by `GenerateMeetToken`. `Debug` never shows the token.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct MeetToken {
    /// Bearer token (a JWT) for the SFU.
    pub token: SecretString,
    /// SFU websocket URL; empty when the server answered with a bare JWT.
    pub url: String,
}

impl MeetToken {
    /// Decode a `GenerateMeetToken` raw-response payload.
    ///
    /// Payloads starting with `0x0a`/`0x12` are decoded as protobuf (up to 3 bytes of trailing
    /// zero padding tolerated); anything else, or undecodable protobuf, is taken as a UTF-8 JWT
    /// with trailing zero bytes removed. An empty token is a [`Error::Protocol`].
    ///
    /// ```
    /// use secrecy::ExposeSecret as _;
    /// use mezon_sdk::agent::MeetToken;
    ///
    /// let t = MeetToken::decode(b"eyJhbGciOiJIUzI1NiJ9.payload.sig")?;
    /// assert_eq!(t.token.expose_secret(), "eyJhbGciOiJIUzI1NiJ9.payload.sig");
    /// assert_eq!(t.url, "");
    /// assert!(MeetToken::decode(b"").is_err());
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    pub fn decode(payload: &[u8]) -> Result<Self> {
        let looks_proto = matches!(payload.first(), Some(0x0a | 0x12));
        let decoded = if looks_proto {
            decode_padded(payload)
        } else {
            None
        };
        let (token, url) = if let Some(r) = decoded {
            (r.token, r.url)
        } else {
            let end = payload.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
            let text =
                std::str::from_utf8(payload.get(..end).unwrap_or_default()).map_err(|_| {
                    Error::Protocol("meet token response is neither protobuf nor UTF-8".into())
                })?;
            (text.to_owned(), String::new())
        };
        if token.is_empty() {
            return Err(Error::Protocol("empty meet token".into()));
        }
        Ok(Self {
            token: SecretString::from(token),
            url,
        })
    }
}

fn decode_padded(payload: &[u8]) -> Option<GenerateMeetTokenResponse> {
    (0..=3usize).find_map(|strip| {
        let end = payload.len().checked_sub(strip)?;
        let (body, pad) = payload.split_at(end);
        if pad.iter().any(|b| *b != 0) {
            return None;
        }
        GenerateMeetTokenResponse::decode(body).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret as _;

    const CHANNEL: i64 = 1_840_651_530_236_071_936;

    fn golden(endpoint: &[u8]) -> Vec<u8> {
        let mut b = vec![0x08];
        prost::encoding::encode_varint(u64::try_from(CHANNEL).unwrap(), &mut b);
        b.extend_from_slice(&[0x12, 7]);
        b.extend_from_slice(b"voice-1");
        b.extend_from_slice(&[0x1a, 4]);
        b.extend_from_slice(b"bot;");
        b.extend_from_slice(endpoint);
        b
    }

    fn req() -> MeetTokenRequest {
        MeetTokenRequest::new(CHANNEL)
            .room_name("voice-1")
            .metadata("bot;")
    }

    #[test]
    fn endpoint_field_presence() {
        assert_eq!(req().encode(), golden(&[]));
        assert_eq!(req().current_endpoint_id(0).encode(), golden(&[0x20, 0x00]));
        assert_eq!(req().current_endpoint_id(4).encode(), golden(&[0x20, 0x04]));
        let decoded =
            GenerateMeetTokenRequest::decode(req().current_endpoint_id(0).encode().as_slice())
                .unwrap();
        assert_eq!(decoded.current_endpoint_id, 0);
        assert_eq!(decoded.channel_id, CHANNEL);
        assert_eq!(MeetTokenRequest::new(0_i64).encode(), Vec::<u8>::new());
    }

    #[test]
    fn api_request_event_carries_the_body() {
        let ev = req().current_endpoint_id(0).to_api_request_event();
        assert_eq!(
            (ev.api_index, ev.api_name.as_str()),
            (165, "GenerateMeetToken")
        );
        assert_eq!(ev.body.as_ref(), golden(&[0x20, 0x00]).as_slice());
    }

    #[test]
    fn index_matches_the_shared_table() {
        assert_eq!(
            crate::socket::api_name::index_of(GENERATE_MEET_TOKEN_API_NAME),
            Some(GENERATE_MEET_TOKEN_API_INDEX)
        );
    }

    #[test]
    fn decodes_protobuf_with_and_without_padding() {
        let body = GenerateMeetTokenResponse {
            token: "jwt".into(),
            url: "wss://sfu.mezon.test/ws".into(),
        }
        .encode_to_vec();
        for pad in 0..=3 {
            let mut p = body.clone();
            p.extend(std::iter::repeat_n(0u8, pad));
            let t = MeetToken::decode(&p).unwrap();
            assert_eq!(t.token.expose_secret(), "jwt");
            assert_eq!(t.url, "wss://sfu.mezon.test/ws");
        }
        let url_first = GenerateMeetTokenResponse {
            token: "t".into(),
            url: "u".into(),
        }
        .encode_to_vec();
        assert_eq!(url_first.first(), Some(&0x0a));
    }

    #[test]
    fn raw_jwt_fallback_and_errors() {
        let t = MeetToken::decode(b"eyJhbGciOiJIUzI1NiJ9.payload.sig\0\0").unwrap();
        assert_eq!(t.token.expose_secret(), "eyJhbGciOiJIUzI1NiJ9.payload.sig");
        assert!(!format!("{t:?}").contains("payload"));
        // Looks like protobuf but is not: falls back to text.
        let t = MeetToken::decode(b"\x0a\xff garbage").err();
        assert!(matches!(t, Some(Error::Protocol(_))));
        assert!(MeetToken::decode(b"\0\0").is_err());
        let only_url = GenerateMeetTokenResponse {
            token: String::new(),
            url: "u".into(),
        }
        .encode_to_vec();
        assert!(MeetToken::decode(&only_url).is_err());
    }

    proptest::proptest! {
        #[test]
        fn decode_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = MeetToken::decode(&bytes);
        }
    }
}
