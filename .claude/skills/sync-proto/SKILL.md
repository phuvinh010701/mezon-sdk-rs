---
name: sync-proto
description: Update the vendored Mezon .proto files and regenerate Rust types. Use when the upstream mezon-protocol changed or a field/message is missing.
---

1. `just sync-proto` (clones mezonai/mezon-protocol, copies api.proto + realtime.proto, rewrites `crates/mezon-protocol/PROTO_LOCK`).
2. `just ci`; fix compile errors caused by renamed/removed fields.
3. `git diff crates/mezon-protocol/proto`: summarise added/removed messages and fields; update `docs/03-protocol.md` and the parity matrix if behaviour or capabilities changed.
4. Commit as `chore(protocol): sync mezon-protocol <short sha>`.
