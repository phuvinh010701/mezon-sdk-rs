# 00 — Charter

## Goal
A Rust SDK that lets developers build Mezon bots with the same capabilities as `mezon-sdk-python` v1.8.x, with
better correctness, resource safety and observability, and with first-class typing.

## Principles
1. **Correctness over speed of porting.** The protocol is the spec; Python is a reference, not an oracle.
2. **Make illegal states unrepresentable**: typed IDs, typed events, builder-validated config, typestate only where it pays.
3. **Ownership instead of convention**: connections, tasks and DB handles are released by RAII and `shutdown().await`,
   not by remembering to call `close()` (the Python repo has several fixes for leaked sessions/loops).
4. **Explicit over implicit**: no hidden network calls at login, no on-disk cache unless enabled, no global logging setup.
5. **Evidence-driven choices**: every dependency and pattern is verified against current docs on a recorded date
   (docs/06-research-protocol.md). Training-data memory is not evidence.
6. **Lazy where it counts**: smallest dependency set that works; delete before abstracting (see ADR-0012 for JWT).

## Non-goals (for now)
- Voice/WebRTC media transport (events only), user-account (non-bot) login flows, WASM target, a CLI, a server.
- Wire compatibility with unsupported/legacy server versions.
- Re-implementing the TypeScript SDK's browser-specific code (e.g. abridged TCP adapter) — Node/server parts only.

## Quality bars (each is enforced by a gate, see docs/05)
| Bar | Gate |
|-----|------|
| No lint/format/doc/typo/licence/advisory regressions | `just ci` on every PR |
| No accidental public API breaks after 0.1 | cargo-semver-checks in CI |
| Protocol codec ≥ 95% line coverage; whole workspace ≥ 80% | cargo-llvm-cov report in CI (informational until M3, then gating) |
| Frame parser never panics | cargo-fuzz target (nightly, scheduled CI) |
| Reconnect/shutdown has no leaked tasks | tests assert `TaskTracker` is empty after `shutdown()` |
| Behaviour matches real server | live smoke test (opt-in, `MEZON_E2E=1`, bot credentials from env) |
| Secrets never logged | test that `Debug`/tracing output of config/session contains no token |

## Definition of done (any change)
`just ci` green · tests for new behaviour (written first for protocol/state logic) · rustdoc with compiling example for public items ·
parity matrix row updated · ADR added/superseded if a decision changed · Conventional Commit message.
