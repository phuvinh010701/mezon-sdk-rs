//! "Abridged" TCP transport (the TypeScript SDK's default; docs/research/socket.md §1b, §2).
//!
//! Frames: realtime envelopes are 4-byte aligned with a length prefix, raw API chunks carry an
//! 11-byte header, pongs are 3 bytes. The codec is pure and tested without sockets; TLS wraps it.

use std::sync::Arc;
use std::time::Duration;

use bytes::{Buf as _, BufMut as _, Bytes, BytesMut};
use mezon_protocol::api::ChannelMessage;
use mezon_protocol::rtapi::Envelope;
use mezon_protocol::rtapi::envelope::Message as Msg;
use prost::Message as _;
use secrecy::{ExposeSecret as _, SecretString};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::codec::Decoder;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::frame::{Inbound, MAX_API_RESPONSE, RawChunk};
use super::link::{Link, Out};
use crate::endpoint::Endpoint;
use crate::error::{Error, Result};

const HANDSHAKE: u8 = 0xEF;
const LEAD_PONG: u8 = 0x00;
const LEAD_RAW: u8 = 0xFF;
const LEAD_EXT: u8 = 0x7F;
const LEAD_WS: u8 = 0x82;
const RAW_HEADER: usize = 11;
/// Largest realtime frame payload (1 MiB, as the reference transport).
pub(crate) const MAX_REALTIME: usize = 1 << 20;
const QUEUE: usize = 256;
/// Upper bound for the TLS/TCP shutdown once the loop has ended (a stuck peer must not hold the task).
pub(crate) const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Handshake: `0xEF`, length/4 (1 byte, or `0x7F` + u24 LE), then the zero-padded token.
pub(crate) fn encode_handshake(token: &str) -> Result<Bytes> {
    let mut payload = token.as_bytes().to_vec();
    while !payload.len().is_multiple_of(4) {
        payload.push(0);
    }
    let len4 = payload.len() / 4;
    let mut out = BytesMut::with_capacity(payload.len() + 4);
    out.put_u8(HANDSHAKE);
    if len4 < usize::from(LEAD_EXT) {
        out.put_u8(u8::try_from(len4).map_err(|_| Error::InvalidInput("token too long".into()))?);
    } else if len4 <= 0x00FF_FFFF {
        out.put_u8(LEAD_EXT);
        out.extend_from_slice(
            &u32::try_from(len4)
                .map_err(|_| Error::InvalidInput("token too long".into()))?
                .to_le_bytes()[..3],
        );
    } else {
        return Err(Error::InvalidInput("token too long".into()));
    }
    out.extend_from_slice(&payload);
    Ok(out.freeze())
}

/// Encode an outgoing item. Envelopes put the cid LAST (ADR/research D4): the server strips trailing
/// zeros of an abridged frame, so ending with the non-zero cid varint protects the payload.
pub(crate) fn encode_out(out: Out) -> Result<Bytes> {
    match out {
        Out::Ping(cid) => {
            let mut b = BytesMut::with_capacity(3);
            b.put_u8(LEAD_PONG);
            b.put_u16(cid);
            Ok(b.freeze())
        }
        Out::Envelope(mut env) => {
            let cid = std::mem::take(&mut env.cid);
            let mut payload = env.encode_to_vec();
            if cid > 0 {
                payload.push(0x08);
                prost::encoding::encode_varint(u64::from(cid.unsigned_abs()), &mut payload);
            }
            if payload.len() > MAX_REALTIME {
                return Err(Error::InvalidInput("realtime frame is too large".into()));
            }
            while !payload.len().is_multiple_of(4) {
                payload.push(0);
            }
            let len4 = payload.len() / 4;
            let mut b = BytesMut::with_capacity(payload.len() + 4);
            if len4 < usize::from(LEAD_EXT) {
                b.put_u8(
                    u8::try_from(len4)
                        .map_err(|_| Error::InvalidInput("frame too large".into()))?,
                );
            } else {
                b.put_u8(LEAD_EXT);
                b.extend_from_slice(
                    &u32::try_from(len4)
                        .map_err(|_| Error::InvalidInput("frame too large".into()))?
                        .to_le_bytes()[..3],
                );
            }
            b.extend_from_slice(&payload);
            Ok(b.freeze())
        }
    }
}

/// Decode a padded protobuf payload: try it as is, then with 1..=3 trailing zero bytes removed
/// (never strip blindly: a legitimate trailing zero would be lost).
fn decode_padded<M: prost::Message + Default>(payload: &[u8]) -> Option<M> {
    (0..=3usize).find_map(|strip| {
        let end = payload.len().checked_sub(strip)?;
        if strip > 0 && payload.get(end..)?.iter().any(|b| *b != 0) {
            return None;
        }
        M::decode(&payload[..end]).ok()
    })
}

fn decode_envelope(payload: &[u8]) -> Result<Envelope> {
    decode_padded::<Envelope>(payload)
        .ok_or_else(|| Error::Protocol("undecodable realtime frame".into()))
}

/// Legacy servers forward a bare `ChannelMessage` inside a WebSocket-style frame.
fn decode_ws_payload(payload: &[u8]) -> Result<Envelope> {
    if let Some(env) = decode_padded::<Envelope>(payload)
        && (env.cid != 0 || env.message.is_some())
    {
        return Ok(env);
    }
    match decode_padded::<ChannelMessage>(payload) {
        Some(m) if m.message_id != 0 && m.channel_id != 0 => Ok(Envelope {
            cid: 0,
            message: Some(Msg::ChannelMessage(m)),
        }),
        _ => Err(Error::Protocol("undecodable websocket-framed event".into())),
    }
}

/// Streaming decoder for the server → client direction. Raw API chunks are passed through as
/// [`Inbound::Chunk`]; the connection core reassembles them.
#[derive(Debug, Default)]
pub(crate) struct AbridgedDecoder {}

impl Decoder for AbridgedDecoder {
    type Item = Inbound;
    type Error = Error;

    #[allow(clippy::too_many_lines)] // one flat match over the frame lead bytes reads best
    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Inbound>> {
        loop {
            let Some(&lead) = src.first() else {
                return Ok(None);
            };
            match lead {
                LEAD_PONG => {
                    if src.len() < 3 {
                        return Ok(None);
                    }
                    let cid = u16::from_be_bytes([src[1], src[2]]);
                    src.advance(3);
                    return Ok(Some(Inbound::Pong(cid)));
                }
                LEAD_RAW => {
                    if src.len() < RAW_HEADER {
                        return Ok(None);
                    }
                    let cid = u16::from_be_bytes([src[1], src[2]]);
                    let code = u32::from_be_bytes([src[3], src[4], src[5], src[6]]);
                    let len = u32::from_be_bytes([src[7], src[8], src[9], src[10]]) as usize;
                    if len > MAX_API_RESPONSE {
                        return Err(Error::Protocol(
                            "raw response chunk exceeds the size cap".into(),
                        ));
                    }
                    if src.len() < RAW_HEADER + len {
                        src.reserve(RAW_HEADER + len - src.len());
                        return Ok(None);
                    }
                    src.advance(RAW_HEADER);
                    let payload = src.split_to(len).freeze();
                    return Ok(Some(Inbound::Chunk(RawChunk { cid, code, payload })));
                }
                LEAD_WS => {
                    if src.len() < 2 {
                        return Ok(None);
                    }
                    if src[1] & 0x80 != 0 {
                        return Err(Error::Protocol(
                            "server sent a masked websocket frame".into(),
                        ));
                    }
                    let (hdr, len) = match src[1] & 0x7F {
                        n @ 0..=125 => (2usize, usize::from(n)),
                        126 => {
                            if src.len() < 4 {
                                return Ok(None);
                            }
                            (4, usize::from(u16::from_be_bytes([src[2], src[3]])))
                        }
                        _ => {
                            if src.len() < 10 {
                                return Ok(None);
                            }
                            if src[2..6] != [0, 0, 0, 0] {
                                return Err(Error::Protocol(
                                    "websocket frame length overflow".into(),
                                ));
                            }
                            (
                                10,
                                u32::from_be_bytes([src[6], src[7], src[8], src[9]]) as usize,
                            )
                        }
                    };
                    if len > MAX_REALTIME {
                        return Err(Error::Protocol("websocket-framed event too large".into()));
                    }
                    if src.len() < hdr + len {
                        src.reserve(hdr + len - src.len());
                        return Ok(None);
                    }
                    src.advance(hdr);
                    let payload = src.split_to(len);
                    match decode_ws_payload(&payload) {
                        Ok(e) => return Ok(Some(Inbound::Envelope(e))),
                        Err(e) => {
                            tracing::warn!(error = %e, len, "dropping undecodable websocket-framed event");
                        }
                    }
                }
                n @ 0x01..=0x7F => {
                    let (hdr, len) = if n == LEAD_EXT {
                        if src.len() < 4 {
                            return Ok(None);
                        }
                        (
                            4usize,
                            u32::from_le_bytes([src[1], src[2], src[3], 0]) as usize * 4,
                        )
                    } else {
                        (1usize, usize::from(n) * 4)
                    };
                    if len > MAX_REALTIME {
                        return Err(Error::Protocol(
                            "realtime frame exceeds the size cap".into(),
                        ));
                    }
                    if src.len() < hdr + len {
                        src.reserve(hdr + len - src.len());
                        return Ok(None);
                    }
                    src.advance(hdr);
                    let payload = src.split_to(len);
                    match decode_envelope(&payload) {
                        Ok(e) => return Ok(Some(Inbound::Envelope(e))),
                        Err(e) => {
                            // The frame is already consumed, so the stream is still in sync: skip it.
                            tracing::warn!(error = %e, len, "dropping undecodable realtime frame");
                        }
                    }
                }
                other => {
                    return Err(Error::Protocol(format!(
                        "unexpected lead byte 0x{other:02x}"
                    )));
                }
            }
        }
    }
}

/// Write and flush `bytes`, giving up when `cancel` fires (a peer that stops reading must not pin
/// the task). Returns false when the stream is unusable or cancelled.
async fn write_frame<W: AsyncWrite + Unpin>(
    wr: &mut W,
    bytes: &[u8],
    cancel: &CancellationToken,
) -> bool {
    tokio::select! {
        () = cancel.cancelled() => false,
        r = async {
            wr.write_all(bytes).await?;
            wr.flush().await
        } => r.is_ok(),
    }
}

/// Shut the write half down, bounded by [`CLOSE_TIMEOUT`].
async fn close<W: AsyncWrite + Unpin>(wr: &mut W) {
    if timeout(CLOSE_TIMEOUT, wr.shutdown()).await.is_err() {
        tracing::debug!("tcp shutdown timed out");
    }
}

/// Run the TCP I/O loop over any byte stream (TLS in production, plain/duplex in tests).
pub(crate) async fn run_stream<S>(
    stream: S,
    handshake: Bytes,
    mut out_rx: mpsc::Receiver<Out>,
    in_tx: mpsc::Sender<Inbound>,
    cancel: CancellationToken,
) where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (mut rd, mut wr) = tokio::io::split(stream);
    if !write_frame(&mut wr, &handshake, &cancel).await {
        close(&mut wr).await;
        return;
    }
    let mut dec = AbridgedDecoder::default();
    let mut buf = BytesMut::with_capacity(16 * 1024);
    'io: loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            out = out_rx.recv() => {
                let Some(out) = out else { break };
                match encode_out(out) {
                    Ok(bytes) => {
                        if !write_frame(&mut wr, &bytes, &cancel).await {
                            break;
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "dropping unencodable outgoing frame"),
                }
            }
            n = rd.read_buf(&mut buf) => {
                match n {
                    Ok(0) | Err(_) => break,
                    Ok(_) => loop {
                        match dec.decode(&mut buf) {
                            Ok(Some(inb)) => {
                                tokio::select! {
                                    () = cancel.cancelled() => break 'io,
                                    r = in_tx.send(inb) => if r.is_err() { break 'io },
                                }
                            }
                            Ok(None) => break,
                            Err(e) => {
                                tracing::warn!(error = %e, "tcp stream desynchronised; closing");
                                break 'io;
                            }
                        }
                    },
                }
            }
        }
    }
    close(&mut wr).await;
}

fn tls_config() -> Result<Arc<tokio_rustls::rustls::ClientConfig>> {
    use rustls_platform_verifier::ConfigVerifierExt as _;
    let cfg = tokio_rustls::rustls::ClientConfig::with_platform_verifier().map_err(|e| {
        Error::Network {
            context: "tls configuration",
            source: Box::new(e),
        }
    })?;
    Ok(Arc::new(cfg))
}

/// Connect over TCP (TLS when the endpoint is secure) and spawn the I/O task.
pub(crate) async fn connect(
    endpoint: &Endpoint,
    token: &SecretString,
    tracker: &TaskTracker,
    cancel: CancellationToken,
) -> Result<Link> {
    let handshake = encode_handshake(token.expose_secret())?;
    let tcp = tokio::net::TcpStream::connect((endpoint.host(), endpoint.port()))
        .await
        .map_err(|e| Error::Network {
            context: "tcp connect",
            source: Box::new(e),
        })?;
    let _ = tcp.set_nodelay(true);
    let (out_tx, out_rx) = mpsc::channel(QUEUE);
    let (in_tx, in_rx) = mpsc::channel(QUEUE);
    if endpoint.is_secure() {
        let name =
            tokio_rustls::rustls::pki_types::ServerName::try_from(endpoint.host().to_owned())
                .map_err(|e| Error::InvalidInput(format!("invalid tls server name: {e}")))?;
        let tls = tokio_rustls::TlsConnector::from(tls_config()?)
            .connect(name, tcp)
            .await
            .map_err(|e| Error::Network {
                context: "tls handshake",
                source: Box::new(e),
            })?;
        tracker.spawn(run_stream(tls, handshake, out_rx, in_tx, cancel));
    } else {
        tracker.spawn(run_stream(tcp, handshake, out_rx, in_tx, cancel));
    }
    Ok(Link {
        tx: out_tx,
        rx: in_rx,
    })
}

#[cfg(test)]
mod tests {
    use mezon_protocol::rtapi::{Ping, Pong};
    use proptest::prelude::*;

    use super::*;

    fn dec_all(bytes: &[u8]) -> Vec<Inbound> {
        let mut d = AbridgedDecoder::default();
        let mut b = BytesMut::from(bytes);
        let mut out = vec![];
        while let Some(i) = d.decode(&mut b).unwrap() {
            out.push(i);
        }
        assert!(b.is_empty(), "leftover {b:?}");
        out
    }

    /// What the server would send for an envelope: payload (cid first, as prost writes it) + padding.
    fn server_frame(env: &Envelope) -> Vec<u8> {
        let mut payload = env.encode_to_vec();
        while !payload.len().is_multiple_of(4) {
            payload.push(0);
        }
        let len4 = payload.len() / 4;
        let mut v = if len4 < 0x7F {
            vec![u8::try_from(len4).unwrap()]
        } else {
            let mut h = vec![LEAD_EXT];
            h.extend_from_slice(&u32::try_from(len4).unwrap().to_le_bytes()[..3]);
            h
        };
        v.extend_from_slice(&payload);
        v
    }

    #[test]
    fn handshake_short_and_extended() {
        let h = encode_handshake("abcde").unwrap(); // 5 bytes -> padded to 8 -> len4 = 2
        assert_eq!(&h[..], b"\xEF\x02abcde\0\0\0");
        let long = "x".repeat(4 * 200);
        let h = encode_handshake(&long).unwrap();
        assert_eq!(&h[..5], &[0xEF, 0x7F, 200, 0, 0]);
        assert_eq!(h.len(), 5 + 800);
    }

    #[test]
    fn ping_is_three_bytes() {
        assert_eq!(
            &encode_out(Out::Ping(0x0102)).unwrap()[..],
            &[0x00, 0x01, 0x02]
        );
        assert!(matches!(
            dec_all(&[0x00, 0x01, 0x02])[0],
            Inbound::Pong(0x0102)
        ));
    }

    #[test]
    fn outgoing_envelope_puts_the_cid_last_and_is_aligned() {
        let env = Envelope {
            cid: 5,
            message: Some(Msg::Ping(Ping {})),
        };
        let b = encode_out(Out::Envelope(env)).unwrap();
        let len4 = usize::from(b[0]);
        assert_eq!(b.len(), 1 + len4 * 4);
        let payload = &b[1..];
        // Ping is field 22 (tag 0xB2 0x01) with empty body, then 0x08 0x05, then zero padding.
        assert_eq!(payload, &[0xB2, 0x01, 0x00, 0x08, 0x05, 0, 0, 0]);
        assert_eq!(decode_envelope(payload).unwrap().cid, 5);
    }

    #[test]
    fn payload_ending_in_a_real_zero_survives_because_the_cid_is_last() {
        // A message whose last encoded byte would be 0x00 without cid-last.
        let env = Envelope {
            cid: 9,
            message: Some(Msg::Ping(Ping {})),
        };
        let b = encode_out(Out::Envelope(env.clone())).unwrap();
        // Server-side trailing zero stripping must not damage the frame: strip all trailing zeros, re-pad.
        let mut p = b[1..].to_vec();
        while p.last() == Some(&0) {
            p.pop();
        }
        assert_eq!(decode_envelope(&p).unwrap(), env);
    }

    #[test]
    fn decodes_server_envelopes_short_and_extended() {
        let small = Envelope {
            cid: 3,
            message: Some(Msg::Pong(Pong {})),
        };
        let Inbound::Envelope(e) = &dec_all(&server_frame(&small))[0] else {
            panic!()
        };
        assert_eq!(e, &small);

        let big = Envelope {
            cid: 4,
            message: Some(Msg::Error(mezon_protocol::rtapi::Error {
                code: 1,
                message: "m".repeat(600),
                ..Default::default()
            })),
        };
        let frame = server_frame(&big);
        assert_eq!(frame[0], LEAD_EXT);
        let Inbound::Envelope(e) = &dec_all(&frame)[0] else {
            panic!()
        };
        assert_eq!(e, &big);
    }

    #[test]
    fn padded_payload_ending_in_real_zero_data_decodes() {
        // field 2 (varint) = 0 encodes as 10 00; with padding 2 -> 10 00 00 00 ... must not be mangled.
        let env = Envelope {
            cid: 1,
            message: None,
        };
        let mut p = env.encode_to_vec(); // 08 01
        p.extend_from_slice(&[0, 0]);
        assert_eq!(decode_envelope(&p).unwrap(), env);
    }

    #[test]
    fn raw_chunks_with_length_prefix_are_split_off_the_stream() {
        let chunk = |cid: u16, code: u32, payload: &[u8]| {
            let mut v = vec![LEAD_RAW];
            v.extend_from_slice(&cid.to_be_bytes());
            v.extend_from_slice(&code.to_be_bytes());
            v.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
            v.extend_from_slice(payload);
            v
        };
        let mut all = chunk(8, 0, b"ab");
        all.extend(chunk(8, 0xFF, b"cd"));
        let out = dec_all(&all);
        assert_eq!(out.len(), 2);
        let (Inbound::Chunk(a), Inbound::Chunk(b)) = (&out[0], &out[1]) else {
            panic!()
        };
        assert_eq!((a.cid, a.code, &a.payload[..]), (8, 0, &b"ab"[..]));
        assert_eq!((b.cid, b.code, &b.payload[..]), (8, 0xFF, &b"cd"[..]));
    }

    #[test]
    fn websocket_framed_events_and_legacy_channel_messages() {
        let env = Envelope {
            cid: 0,
            message: Some(Msg::Pong(Pong {})),
        };
        let payload = env.encode_to_vec();
        let mut f = vec![LEAD_WS, u8::try_from(payload.len()).unwrap()];
        f.extend_from_slice(&payload);
        let Inbound::Envelope(e) = &dec_all(&f)[0] else {
            panic!()
        };
        assert_eq!(e, &env);

        let legacy = ChannelMessage {
            message_id: 5,
            channel_id: 6,
            ..Default::default()
        }
        .encode_to_vec();
        let mut f = vec![LEAD_WS, u8::try_from(legacy.len()).unwrap()];
        f.extend_from_slice(&legacy);
        let Inbound::Envelope(e) = &dec_all(&f)[0] else {
            panic!()
        };
        assert!(matches!(&e.message, Some(Msg::ChannelMessage(m)) if m.message_id == 5));
    }

    #[test]
    fn rejects_desync_masked_and_oversize() {
        let mut d = AbridgedDecoder::default();
        assert!(
            d.decode(&mut BytesMut::from(&[0x80u8, 0][..])).is_err(),
            "unknown lead byte"
        );
        assert!(
            d.decode(&mut BytesMut::from(&[LEAD_WS, 0x81, 0, 0, 0, 0][..]))
                .is_err(),
            "masked"
        );
        let mut huge = BytesMut::from(&[LEAD_EXT][..]);
        huge.extend_from_slice(&u32::to_le_bytes(0x00FF_FFFF)[..3]);
        assert!(d.decode(&mut huge).is_err(), "oversize");
        let mut raw = BytesMut::from(&[LEAD_RAW, 0, 1, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF][..]);
        assert!(d.decode(&mut raw).is_err(), "raw chunk over the cap");
    }

    proptest! {
        /// Whatever way the byte stream is chopped, the decoded frames are identical.
        #[test]
        fn arbitrary_chunking_yields_the_same_frames(cids in proptest::collection::vec(1i32..65535, 1..8), cut in 1usize..9) {
            let envs: Vec<Envelope> = cids.iter().map(|c| Envelope { cid: *c, message: Some(Msg::Pong(Pong {})) }).collect();
            let wire: Vec<u8> = envs.iter().flat_map(server_frame).collect();
            let mut d = AbridgedDecoder::default();
            let mut buf = BytesMut::new();
            let mut got = vec![];
            for part in wire.chunks(cut) {
                buf.extend_from_slice(part);
                while let Some(Inbound::Envelope(e)) = d.decode(&mut buf).unwrap() { got.push(e); }
            }
            prop_assert_eq!(got, envs);
        }

        /// The decoder never panics on arbitrary input.
        #[test]
        fn never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            let mut d = AbridgedDecoder::default();
            let mut b = BytesMut::from(&bytes[..]);
            for _ in 0..8 { match d.decode(&mut b) { Ok(Some(_)) => {}, _ => break } }
        }

        /// Encoding then decoding (as the server would re-send it) preserves the envelope.
        #[test]
        fn client_encoding_round_trips(cid in 1i32..65535, code in any::<i32>(), msg in "[a-z\\x00]{0,40}") {
            let env = Envelope { cid, message: Some(Msg::Error(mezon_protocol::rtapi::Error { code, message: msg, ..Default::default() })) };
            let b = encode_out(Out::Envelope(env.clone())).unwrap();
            let mut d = AbridgedDecoder::default();
            let out = d.decode(&mut BytesMut::from(&b[..])).unwrap().unwrap();
            let Inbound::Envelope(e) = out else { panic!() };
            prop_assert_eq!(e, env);
        }
    }

    #[tokio::test]
    async fn stream_loop_sends_handshake_then_frames_and_delivers_inbound() {
        let (client, mut server) = tokio::io::duplex(64 * 1024);
        let (out_tx, out_rx) = mpsc::channel(8);
        let (in_tx, mut in_rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run_stream(
            client,
            encode_handshake("tok").unwrap(),
            out_rx,
            in_tx,
            cancel.clone(),
        ));

        let mut hs = [0u8; 6];
        server.read_exact(&mut hs).await.unwrap();
        assert_eq!(&hs, b"\xEF\x01tok\0");

        out_tx.send(Out::Ping(7)).await.unwrap();
        let mut ping = [0u8; 3];
        server.read_exact(&mut ping).await.unwrap();
        assert_eq!(ping, [0, 0, 7]);

        server.write_all(&[0, 0, 7]).await.unwrap();
        assert!(matches!(in_rx.recv().await, Some(Inbound::Pong(7))));

        server.write_all(&[0x99]).await.unwrap(); // desync: the transport must close, not panic
        assert!(in_rx.recv().await.is_none());
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_stops_reading_cannot_pin_the_task_after_cancel() {
        // 16-byte pipe nobody reads: the handshake write blocks forever without cancellation.
        let (client, _server) = tokio::io::duplex(16);
        let (_out_tx, out_rx) = mpsc::channel(8);
        let (in_tx, _in_rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run_stream(
            client,
            encode_handshake(&"t".repeat(400)).unwrap(),
            out_rx,
            in_tx,
            cancel.clone(),
        ));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!task.is_finished(), "blocked on the write");
        cancel.cancel();
        tokio::time::timeout(CLOSE_TIMEOUT + Duration::from_secs(1), task)
            .await
            .expect("cancel ends the task within the close timeout")
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_blocked_frame_write_is_abandoned_on_cancel() {
        let (client, mut server) = tokio::io::duplex(64);
        let (out_tx, out_rx) = mpsc::channel(8);
        let (in_tx, _in_rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run_stream(
            client,
            encode_handshake("tok").unwrap(),
            out_rx,
            in_tx,
            cancel.clone(),
        ));
        let mut hs = [0u8; 6];
        server.read_exact(&mut hs).await.unwrap();
        // A 4 KiB frame does not fit the 64-byte pipe; the server never reads it.
        let big = Envelope {
            cid: 1,
            message: Some(Msg::Error(mezon_protocol::rtapi::Error {
                message: "x".repeat(4096),
                ..Default::default()
            })),
        };
        out_tx.send(Out::Envelope(big)).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!task.is_finished());
        cancel.cancel();
        tokio::time::timeout(CLOSE_TIMEOUT + Duration::from_secs(1), task)
            .await
            .expect("cancel ends the task")
            .unwrap();
    }
}
