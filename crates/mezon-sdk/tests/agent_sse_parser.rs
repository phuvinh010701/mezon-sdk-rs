//! Property tests for the SSE parser: chunking never changes the result, and nothing panics.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use mezon_sdk::agent::sse::{SseEvent, SseParser};
use proptest::prelude::*;

fn parse_chunks(chunks: &[&[u8]], max_line: usize, max_event: usize) -> (Vec<SseEvent>, bool) {
    let mut p = SseParser::with_limits(max_line, max_event);
    let mut out = Vec::new();
    for c in chunks {
        if p.feed(c, &mut out).is_err() {
            return (out, true);
        }
    }
    (out, false)
}

/// Streams built from SSE-relevant tokens, so that events actually get dispatched.
fn sse_stream() -> impl Strategy<Value = Vec<u8>> {
    let token = prop_oneof![
        Just(b"data".to_vec()),
        Just(b"data:".to_vec()),
        Just(b"data: ".to_vec()),
        Just(b"event: ".to_vec()),
        Just(b"id: ".to_vec()),
        Just(b"retry: 12".to_vec()),
        Just(b": ok".to_vec()),
        Just(b"\n".to_vec()),
        Just(b"\r".to_vec()),
        Just(b"\r\n".to_vec()),
        Just(b"\n\n".to_vec()),
        Just(b"\xEF\xBB\xBF".to_vec()),
        Just("é👋".as_bytes().to_vec()),
        Just(b"\0".to_vec()),
        "[a-z{}\":, ]{0,8}".prop_map(String::into_bytes),
        proptest::collection::vec(any::<u8>(), 0..4),
    ];
    proptest::collection::vec(token, 0..40).prop_map(|v| v.concat())
}

fn split_at_points(input: &[u8], mut points: Vec<usize>) -> Vec<&[u8]> {
    points.iter_mut().for_each(|p| *p %= input.len() + 1);
    points.sort_unstable();
    let mut chunks = Vec::new();
    let mut last = 0;
    for p in points {
        chunks.push(&input[last..p]);
        last = p;
    }
    chunks.push(&input[last..]);
    chunks
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn arbitrary_chunking_yields_identical_events(
        input in sse_stream(),
        points in proptest::collection::vec(any::<usize>(), 0..12),
    ) {
        let whole = parse_chunks(&[&input], usize::MAX, usize::MAX);
        let chunks = split_at_points(&input, points);
        prop_assert_eq!(parse_chunks(&chunks, usize::MAX, usize::MAX), whole.clone());
        let bytewise: Vec<&[u8]> = input.chunks(1).collect();
        prop_assert_eq!(parse_chunks(&bytewise, usize::MAX, usize::MAX), whole);
    }

    #[test]
    fn chunking_is_irrelevant_with_caps_too(
        input in sse_stream(),
        points in proptest::collection::vec(any::<usize>(), 0..12),
        max_line in 1usize..64,
        max_event in 1usize..64,
    ) {
        let whole = parse_chunks(&[&input], max_line, max_event);
        let chunks = split_at_points(&input, points);
        prop_assert_eq!(parse_chunks(&chunks, max_line, max_event), whole);
    }

    #[test]
    fn random_bytes_never_panic(input in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let (events, _) = parse_chunks(&[&input], 256, 256);
        for e in events {
            prop_assert!(!e.event.is_empty());
            prop_assert!(!e.data.contains('\r'));
        }
    }

    #[test]
    fn data_round_trips(lines in proptest::collection::vec("[^\r\n]{0,20}", 1..5)) {
        let mut wire = String::new();
        for l in &lines {
            wire.push_str("data:");
            wire.push_str(l);
            wire.push('\n');
        }
        wire.push('\n');
        let (events, err) = parse_chunks(&[wire.as_bytes()], usize::MAX, usize::MAX);
        prop_assert!(!err);
        let expected: Vec<String> = lines.iter().map(|l| l.strip_prefix(' ').unwrap_or(l).to_owned()).collect();
        prop_assert_eq!(events.len(), 1);
        prop_assert_eq!(&events[0].data, &expected.join("\n"));
    }
}
