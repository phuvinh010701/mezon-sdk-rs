#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &str| {
    let _ = mezon_sdk::fuzz_api::jwt_claims(data);
});
