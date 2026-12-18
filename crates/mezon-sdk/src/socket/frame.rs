//! Frame decoding for the WebSocket transport and the shared raw-response assembler.
//!
//! Raw API response frame (WebSocket): `0xFF | cid u16 BE | code u32 BE | payload`. The high 16 bits
//! of `code` are the response code (0 = success), the low 16 bits are the fin flag (`0xFF` = last chunk).
//! Anything not starting with `0xFF` is a protobuf `Envelope` (a valid Envelope never starts with 0xFF).
//!
//! Transports only split the byte stream into frames and hand raw chunks to the connection core,
//! which owns the [`RawAssembler`]: it knows which cids are pending, so chunks nobody waits for are
//! dropped before they are buffered.

use std::collections::HashMap;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use mezon_protocol::rtapi::Envelope;
use prost::Message as _;
use tokio::time::Instant;

use crate::error::{Error, Result};

pub(crate) const PREFIX_RAW: u8 = 0xFF;
pub(crate) const WS_RAW_HEADER_LEN: usize = 7;
const CODE_FIN: u32 = 0xFF;
/// Local marker: the response exceeded the accumulation cap (matches the TypeScript SDK).
pub(crate) const CODE_TOO_LARGE: u16 = 0xFFFF;
/// Cap for one assembled raw response (16 MiB, from the reference transport).
pub(crate) const MAX_API_RESPONSE: usize = 16 << 20;
/// Cap for all raw responses being assembled at once on one connection (two full responses).
pub(crate) const MAX_RAW_IN_FLIGHT: usize = 2 * MAX_API_RESPONSE;
/// Incomplete raw streams older than this are dropped (30 s in the Python and TS references).
pub(crate) const RAW_STREAM_TIMEOUT: Duration = Duration::from_secs(30);

/// One chunk of a raw API response, as split off the wire by a transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawChunk {
    pub cid: u16,
    /// High 16 bits: response code; low 16 bits: `0xFF` on the last chunk.
    pub code: u32,
    pub payload: Bytes,
}

/// A fully assembled raw API response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawResponse {
    pub cid: u16,
    /// 0 = success; otherwise an HTTP-like status; `CODE_TOO_LARGE` = local overflow marker.
    pub code: u16,
    pub body: Bytes,
}

/// One decoded inbound frame.
#[derive(Debug, Clone)]
// Envelope is large; boxing would add an allocation per frame for no benefit here.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Inbound {
    Envelope(Envelope),
    Chunk(RawChunk),
    /// TCP-only 3-byte pong carrying the echoed cid.
    Pong(u16),
}

#[derive(Debug)]
struct Stream {
    started: Instant,
    buf: BytesMut,
}

/// Reassembles chunked raw responses with a per-response cap, a total cap across all responses in
/// flight and an age cap (fixes W7).
#[derive(Debug)]
pub(crate) struct RawAssembler {
    streams: HashMap<u16, Stream>,
    max_bytes: usize,
    max_total: usize,
    total: usize,
    max_age: Duration,
}

impl Default for RawAssembler {
    fn default() -> Self {
        Self::new(MAX_API_RESPONSE, MAX_RAW_IN_FLIGHT, RAW_STREAM_TIMEOUT)
    }
}

impl RawAssembler {
    pub(crate) fn new(max_bytes: usize, max_total: usize, max_age: Duration) -> Self {
        Self {
            streams: HashMap::new(),
            max_bytes,
            max_total,
            total: 0,
            max_age,
        }
    }

    fn remove(&mut self, cid: u16) -> Option<BytesMut> {
        let s = self.streams.remove(&cid)?;
        self.total = self.total.saturating_sub(s.buf.len());
        Some(s.buf)
    }

    /// Forget a partial response (its waiter is gone). Returns whether anything was buffered.
    pub(crate) fn discard(&mut self, cid: u16) -> bool {
        self.remove(cid).is_some()
    }

    /// Feed one chunk. Returns a response when the fin chunk arrives or a cap is exceeded.
    pub(crate) fn push(&mut self, chunk: &RawChunk, now: Instant) -> Option<RawResponse> {
        let RawChunk { cid, code, payload } = chunk;
        let (cid, code) = (*cid, *code);
        let fin = code & 0xFFFF == CODE_FIN;
        // Truncation is the point: the high half is the response code.
        #[allow(clippy::cast_possible_truncation)]
        let resp_code = (code >> 16) as u16;
        let buffered = self.streams.get(&cid).map_or(0, |s| s.buf.len());
        if buffered + payload.len() > self.max_bytes || self.total + payload.len() > self.max_total
        {
            self.remove(cid);
            return Some(RawResponse {
                cid,
                code: CODE_TOO_LARGE,
                body: Bytes::new(),
            });
        }
        if fin && buffered == 0 {
            // Single-chunk response: no copy.
            self.streams.remove(&cid);
            return Some(RawResponse {
                cid,
                code: resp_code,
                body: payload.clone(),
            });
        }
        let stream = self.streams.entry(cid).or_insert_with(|| Stream {
            started: now,
            buf: BytesMut::new(),
        });
        stream.buf.extend_from_slice(payload);
        self.total += payload.len();
        if !fin {
            return None;
        }
        let body = self.remove(cid).map(BytesMut::freeze).unwrap_or_default();
        Some(RawResponse {
            cid,
            code: resp_code,
            body,
        })
    }

    /// Drop streams older than `max_age`; returns the cids that were dropped.
    pub(crate) fn sweep(&mut self, now: Instant) -> Vec<u16> {
        let max_age = self.max_age;
        let stale: Vec<u16> = self
            .streams
            .iter()
            .filter(|(_, s)| now.duration_since(s.started) > max_age)
            .map(|(c, _)| *c)
            .collect();
        for c in &stale {
            self.remove(*c);
        }
        stale
    }

    #[cfg(test)]
    pub(crate) fn in_flight(&self) -> usize {
        self.streams.len()
    }

    #[cfg(test)]
    pub(crate) fn buffered(&self) -> usize {
        self.total
    }
}

/// Decode one WebSocket binary message.
///
/// Malformed frames are errors the caller should log and drop (they must not kill the connection).
pub(crate) fn decode_ws(msg: &Bytes) -> Result<Inbound> {
    if msg.first() == Some(&PREFIX_RAW) {
        if msg.len() < WS_RAW_HEADER_LEN {
            return Err(Error::Protocol("raw frame shorter than its header".into()));
        }
        let cid = u16::from_be_bytes([msg[1], msg[2]]);
        let code = u32::from_be_bytes([msg[3], msg[4], msg[5], msg[6]]);
        return Ok(Inbound::Chunk(RawChunk {
            cid,
            code,
            payload: msg.slice(WS_RAW_HEADER_LEN..),
        }));
    }
    Envelope::decode(msg.as_ref())
        .map(Inbound::Envelope)
        .map_err(|e| Error::Protocol(format!("envelope decode: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(cid: u16, code: u32, payload: &[u8]) -> Bytes {
        let mut v = vec![PREFIX_RAW];
        v.extend_from_slice(&cid.to_be_bytes());
        v.extend_from_slice(&code.to_be_bytes());
        v.extend_from_slice(payload);
        Bytes::from(v)
    }

    fn chunk(cid: u16, code: u32, payload: &[u8]) -> RawChunk {
        RawChunk {
            cid,
            code,
            payload: Bytes::copy_from_slice(payload),
        }
    }

    fn push_ws(a: &mut RawAssembler, frame: &Bytes) -> Option<RawResponse> {
        let Inbound::Chunk(c) = decode_ws(frame).unwrap() else {
            panic!("expected a raw chunk")
        };
        a.push(&c, Instant::now())
    }

    #[test]
    fn single_fin_chunk() {
        let mut a = RawAssembler::default();
        let r = push_ws(&mut a, &raw(7, 0x0000_00FF, b"abc")).unwrap();
        assert_eq!((r.cid, r.code, &r.body[..]), (7, 0, &b"abc"[..]));
        assert_eq!(a.in_flight(), 0);
    }

    #[test]
    fn chunks_concatenate_and_carry_the_response_code() {
        let mut a = RawAssembler::default();
        assert!(push_ws(&mut a, &raw(9, 0x0190_0000, b"he")).is_none());
        assert!(push_ws(&mut a, &raw(9, 0x0190_0000, b"ll")).is_none());
        let r = push_ws(&mut a, &raw(9, 0x0190_00FF, b"o")).unwrap();
        assert_eq!((r.code, &r.body[..]), (400, &b"hello"[..]));
        assert_eq!(a.buffered(), 0);
    }

    #[test]
    fn interleaved_cids_are_independent() {
        let mut a = RawAssembler::default();
        let now = Instant::now();
        a.push(&chunk(1, 0, b"a"), now);
        a.push(&chunk(2, 0, b"x"), now);
        assert_eq!(&a.push(&chunk(1, 0xFF, b"b"), now).unwrap().body[..], b"ab");
        assert_eq!(&a.push(&chunk(2, 0xFF, b"y"), now).unwrap().body[..], b"xy");
    }

    #[test]
    fn oversize_is_reported_and_freed() {
        let mut a = RawAssembler::new(4, 100, Duration::from_secs(30));
        let now = Instant::now();
        assert!(a.push(&chunk(3, 0, b"abc"), now).is_none());
        let r = a.push(&chunk(3, 0, b"de"), now).unwrap();
        assert_eq!(r.code, CODE_TOO_LARGE);
        assert_eq!((a.in_flight(), a.buffered()), (0, 0));
    }

    #[test]
    fn total_budget_spans_every_stream() {
        // Each stream is within its own cap, but together they exceed the connection budget.
        let mut a = RawAssembler::new(8, 10, Duration::from_secs(30));
        let now = Instant::now();
        assert!(a.push(&chunk(1, 0, b"aaaa"), now).is_none());
        assert!(a.push(&chunk(2, 0, b"bbbb"), now).is_none());
        assert_eq!(a.buffered(), 8);
        let r = a.push(&chunk(3, 0, b"ccc"), now).unwrap();
        assert_eq!((r.cid, r.code), (3, CODE_TOO_LARGE));
        assert_eq!(a.buffered(), 8, "the other streams keep their data");
        // Finishing a stream releases its share of the budget.
        assert_eq!(
            &a.push(&chunk(1, 0xFF, b""), now).unwrap().body[..],
            b"aaaa"
        );
        assert_eq!(a.buffered(), 4);
        assert!(a.push(&chunk(3, 0, b"cccc"), now).is_none());
    }

    #[test]
    fn discard_releases_the_budget() {
        let mut a = RawAssembler::default();
        a.push(&chunk(4, 0, b"abc"), Instant::now());
        assert!(a.discard(4));
        assert!(!a.discard(4));
        assert_eq!((a.in_flight(), a.buffered()), (0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn stale_streams_are_swept() {
        let mut a = RawAssembler::default();
        a.push(&chunk(5, 0, b"x"), Instant::now());
        tokio::time::advance(Duration::from_secs(31)).await;
        assert_eq!(a.sweep(Instant::now()), vec![5]);
        assert_eq!((a.in_flight(), a.buffered()), (0, 0));
    }

    #[test]
    fn short_raw_header_is_an_error_not_a_panic() {
        assert!(decode_ws(&Bytes::from_static(&[PREFIX_RAW, 0, 1])).is_err());
    }

    #[test]
    fn envelope_round_trip_and_garbage() {
        let env = Envelope {
            cid: 12,
            ..Default::default()
        };
        let Inbound::Envelope(e) = decode_ws(&Bytes::from(env.encode_to_vec())).unwrap() else {
            panic!()
        };
        assert_eq!(e.cid, 12);
        assert!(decode_ws(&Bytes::from_static(&[0x0A, 0xFF, 0xFF])).is_err());
    }
}
