//! Tolerant decoder for the authenticate response.
//!
//! The deployed gateway does not always match `api.proto` (observed live: `Session.user_id`, field 4,
//! arrives length-delimited instead of `int64`). The TypeScript and Python SDKs skip such fields; prost
//! rejects the whole message. This decoder reads field by field and skips what it cannot use.

use mezon_protocol::api;
use prost::bytes::Buf;
use prost::encoding::{DecodeContext, WireType, decode_key, decode_varint, skip_field};

use crate::error::{Error, Result};

fn bad(what: impl std::fmt::Display) -> Error {
    Error::Protocol(format!("session decode: {what}"))
}

fn take<'a>(buf: &mut &'a [u8]) -> Result<&'a [u8]> {
    let len = decode_varint(buf).map_err(bad)?;
    let len = usize::try_from(len).map_err(bad)?;
    if len > buf.len() {
        return Err(bad("truncated field"));
    }
    let (head, tail) = buf.split_at(len);
    *buf = tail;
    Ok(head)
}

/// Decode a `Session`, ignoring fields whose wire type differs from the schema.
pub(crate) fn decode(mut buf: &[u8]) -> Result<api::Session> {
    let mut s = api::Session::default();
    while buf.has_remaining() {
        let (tag, wire) = decode_key(&mut buf).map_err(bad)?;
        match (tag, wire) {
            (1, WireType::Varint) => s.created = decode_varint(&mut buf).map_err(bad)? != 0,
            (4, WireType::Varint) => {
                s.user_id = decode_varint(&mut buf).map_err(bad)?.cast_signed();
            }
            (4, WireType::LengthDelimited) => {
                // A decimal string is usable; anything else leaves 0 (the JWT `uid` claim is used).
                let raw = take(&mut buf)?;
                if let Some(id) = std::str::from_utf8(raw).ok().and_then(|v| v.parse().ok()) {
                    s.user_id = id;
                }
            }
            (5, WireType::Varint) => s.is_remember = decode_varint(&mut buf).map_err(bad)? != 0,
            (2 | 3 | 6..=10, WireType::LengthDelimited) => {
                let value = String::from_utf8(take(&mut buf)?.to_vec())
                    .map_err(|_| bad(format_args!("field {tag} is not UTF-8")))?;
                let slot = match tag {
                    2 => &mut s.token,
                    3 => &mut s.refresh_token,
                    6 => &mut s.api_url,
                    7 => &mut s.id_token,
                    8 => &mut s.ws_url,
                    9 => &mut s.session_id,
                    _ => &mut s.tcp_url,
                };
                *slot = value;
            }
            _ => {
                tracing::debug!(field = tag, ?wire, "skipping unexpected session field");
                skip_field(wire, tag, &mut buf, DecodeContext::default()).map_err(bad)?;
            }
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use prost::Message as _;
    use prost::encoding::{int64, string};

    use super::*;

    #[test]
    fn matches_prost_for_schema_conforming_input() {
        let s = api::Session {
            created: true,
            token: "t".into(),
            refresh_token: "r".into(),
            user_id: 1_840_000_000_000_000_001,
            is_remember: true,
            api_url: "a".into(),
            id_token: "i".into(),
            ws_url: "w".into(),
            session_id: "s".into(),
            tcp_url: "c".into(),
        };
        assert_eq!(decode(&s.encode_to_vec()).unwrap(), s);
    }

    #[test]
    fn a_length_delimited_user_id_does_not_reject_the_session() {
        for (raw, want) in [("42", 42), ("abc", 0), ("", 0)] {
            let mut b = Vec::new();
            string::encode(2, &"tok".to_owned(), &mut b);
            string::encode(4, &raw.to_owned(), &mut b);
            string::encode(8, &"gw".to_owned(), &mut b);
            let s = decode(&b).unwrap();
            assert_eq!(
                (s.token.as_str(), s.user_id, s.ws_url.as_str()),
                ("tok", want, "gw")
            );
        }
    }

    #[test]
    fn unknown_and_mistyped_fields_are_skipped_and_truncation_is_an_error() {
        let mut b = Vec::new();
        int64::encode(2, &5, &mut b); // token with the wrong wire type
        string::encode(99, &"x".to_owned(), &mut b);
        string::encode(3, &"r".to_owned(), &mut b);
        let s = decode(&b).unwrap();
        assert_eq!((s.token.as_str(), s.refresh_token.as_str()), ("", "r"));
        assert!(decode(&[0x12, 0x05, b'a']).is_err());
    }
}
