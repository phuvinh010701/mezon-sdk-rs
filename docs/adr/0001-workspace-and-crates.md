# ADR-0001: Cargo workspace with generated protocol crate

Status: Accepted · Date: 2026-12-18

**Context.** Python commits generated protobuf and drifts from upstream (W12). The SDK and wire types change at different rates.
**Decision.** Workspace: `mezon-protocol` (build-time codegen from vendored `.proto`, upstream commit in `PROTO_LOCK`), `mezon-sdk`, later `mezon-mmn`. Code is generated in `OUT_DIR` by `protox` + `prost-build`; nothing generated is committed.
**Alternatives.** Single crate (couples release cadence; generated code pollutes docs); committed generated code (drift, noisy diffs); `protoc`/buf (extra system dependency).
**Consequences.** First build compiles ~6k proto lines (~seconds, verified in M0). Docs for generated types are suppressed; the SDK re-exports ergonomic wrappers instead. `mezon-protocol` stays unpublished until M1 exit.
**Verify.** `just sync-proto && just ci`.
