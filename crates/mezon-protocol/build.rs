//! Compiles the vendored .proto files with `protox` (pure Rust, no `protoc` install needed)
//! and feeds the descriptor set to `prost-build`. Generated code lives in `OUT_DIR`, never in git,
//! so it cannot drift from `proto/` (a recurring pain in the Python SDK).

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let files = ["proto/api/api.proto", "proto/rtapi/realtime.proto"];
    for f in files {
        println!("cargo:rerun-if-changed={f}");
    }
    let fds = protox::compile(files, ["proto"])?;
    let mut cfg = prost_build::Config::new();
    // Hot-path friendliness: keep raw payloads zero-copy where the schema says `bytes`.
    cfg.bytes(["."]);
    cfg.compile_fds(fds)?;
    Ok(())
}
