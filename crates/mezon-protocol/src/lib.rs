//! Generated protobuf types for the Mezon protocol. See `PROTO_LOCK` for the upstream commit.
#![allow(
    clippy::all,
    clippy::pedantic,
    missing_docs,
    unreachable_pub,
    missing_debug_implementations
)]

/// `mezon.api` package: REST/RPC request and response messages.
pub mod api {
    include!(concat!(env!("OUT_DIR"), "/mezon.api.rs"));
}

/// `mezon.realtime` package: the websocket `Envelope` and its payloads.
pub mod rtapi {
    include!(concat!(env!("OUT_DIR"), "/mezon.realtime.rs"));
}

#[cfg(test)]
mod tests {
    use super::rtapi::Envelope;
    use prost::Message;

    #[test]
    fn envelope_round_trips() {
        let env = Envelope {
            cid: 42,
            ..Default::default()
        };
        let bytes = env.encode_to_vec();
        assert_eq!(Envelope::decode(bytes.as_slice()).unwrap().cid, 42);
    }
}
