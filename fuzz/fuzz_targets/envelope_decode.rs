#![no_main]
use libfuzzer_sys::fuzz_target;
use mezon_protocol::rtapi::Envelope;
use prost::Message as _;

fuzz_target!(|data: &[u8]| {
    if let Ok(env) = Envelope::decode(data) {
        let bytes = env.encode_to_vec();
        assert_eq!(Envelope::decode(&bytes[..]).expect("re-decode"), env);
    }
});
