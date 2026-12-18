# 07 — Roadmap

Each milestone has exit criteria; do not start the next until they hold (spikes may overlap).

| M | Scope | Exit criteria |
|---|-------|---------------|
| **M0 harness** ✅ | Docs, workspace, lints, CI, hooks, skills, protocol crate compiles from vendored proto | `just ci` green locally; CI workflow committed |
| M1 foundations ✅ | Config/builder, typed IDs, errors, redaction, session + JWT claims, HTTP client (auth + RPC plumbing), `list_clans_descs` | wiremock component tests; live smoke: authenticate + list clans (Q1); ADR-0013 accepted; TLS provider unified; decision on publishing mezon-protocol (Q10) |
| M2 socket core ✅ | Mock server, codec, raw assembler, pending map, writer/reader, heartbeat, rate limiter, supervisor + reconnect, shutdown | ADR-0003/0008/0009 accepted; reconnect + shutdown tests; fuzz target for assembler; no leaked tasks |
| M3 events & messaging ✅ | Event enum + dispatcher, channel_message etc., write/update/remove message, reactions, ephemeral, typing, mentions builder | ADR-0007 accepted; byte-equality fixtures vs Python; proptest mention builder; coverage gate on |
| M4 entities & cache ✅ (SQLite deferred) | Clan/Channel/User models, fetch-through caches, DM channels, socket queries, memory + SQLite store | ADR-0010 accepted; cache single-flight tests |
| M5 interactive ✅ | Buttons, dropdowns, forms, quick menu | Snapshot tests of produced payloads; example bot |
| M6 voice/agent ✅ | Voice/streaming events + status, AI-agent SSE, play media | SSE parser fuzzed |
| M7 tokens ✅ (live test open) | `mezon-mmn`: ed25519, address derivation, ZK client, nonce, tx signing | Test vectors from mmn-sdk Go/TS; live send on a test network (Q2) |
| M8 hardening & 0.1 🟨 | Docs/guide parity, examples (echo bot, interactive bot, axum integration), semver baseline | MSRV job green; docs.rs build; first publish via release-plz |

Parallelisable: M5, M6 after M3; M7 after M1 (independent crate).
