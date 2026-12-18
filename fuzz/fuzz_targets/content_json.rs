#![no_main]
use libfuzzer_sys::fuzz_target;
use mezon_sdk::message::ChannelMessageContent;

fuzz_target!(|data: &str| {
    if let Ok(content) = ChannelMessageContent::from_json(data) {
        // Anything we accept must serialise again and survive a second round trip unchanged.
        if let Ok(json) = content.to_json() {
            let again = ChannelMessageContent::from_json(&json).expect("own output parses");
            assert_eq!(again.to_json().ok(), Some(json));
        }
    }
});
