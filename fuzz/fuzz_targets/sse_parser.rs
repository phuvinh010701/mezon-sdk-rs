#![no_main]
use libfuzzer_sys::fuzz_target;
use mezon_sdk::agent::sse::SseParser;

fuzz_target!(|data: &[u8]| {
    let mut whole = SseParser::new();
    let mut a = Vec::new();
    let _ = whole.feed(data, &mut a);

    // Byte-by-byte feeding must produce the same events.
    let mut parts = SseParser::new();
    let mut b = Vec::new();
    for byte in data {
        if parts.feed(std::slice::from_ref(byte), &mut b).is_err() {
            return;
        }
    }
    if whole.feed(&[], &mut a).is_ok() {
        assert_eq!(a, b);
    }
});
