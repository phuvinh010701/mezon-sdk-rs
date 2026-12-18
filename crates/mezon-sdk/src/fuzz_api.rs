//! Entry points for the cargo-fuzz targets (`__fuzz` feature; not public API).

use bytes::BytesMut;
use tokio_util::codec::Decoder as _;

use crate::socket::tcp::AbridgedDecoder;

/// Feed arbitrary bytes to the abridged TCP decoder, in two different chunkings, and check both agree
/// on the number of frames (the decoder must never panic or hang).
pub fn tcp_decode(bytes: &[u8], split: usize) -> usize {
    let run = |chunks: Vec<&[u8]>| {
        let mut dec = AbridgedDecoder::default();
        let mut buf = BytesMut::new();
        let mut frames = 0;
        for c in chunks {
            buf.extend_from_slice(c);
            loop {
                match dec.decode(&mut buf) {
                    Ok(Some(_)) => frames += 1,
                    Ok(None) => break,
                    Err(_) => return frames,
                }
            }
        }
        frames
    };
    let cut = split.min(bytes.len());
    let whole = run(vec![bytes]);
    let (a, b) = bytes.split_at(cut);
    let parts = run(vec![a, b]);
    assert_eq!(whole, parts, "chunking changed the decoded frames");
    whole
}

/// Decode a JWT claims segment the way the session logic does.
pub fn jwt_claims(token: &str) -> bool {
    crate::jwt::decode_claims(token).is_ok()
}
