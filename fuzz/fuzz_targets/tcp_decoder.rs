#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let split = data.first().map_or(0, |b| usize::from(*b));
    let _ = mezon_sdk::fuzz_api::tcp_decode(data, split);
});
