# 05 — Testing strategy

The Python suite's weak spots (hand-built messages, reconnect, resource leaks) were found in production *(git log fixes)*. Our strategy puts the
heaviest tests exactly there.

## Pyramid
| Layer | Tooling | What | Gate |
|-------|---------|------|------|
| Unit | `#[test]`, proptest | codec (frame parse/assemble), cid allocator, mention indices, jwt claims, id (de)serialisation, redaction | `just test` |
| Component (mock server) | in-process tokio-tungstenite server + wiremock | login → connect → request/response → event delivery; heartbeat timeout; reconnect with backoff; shutdown leaves no tasks; 429 / Retry-After; chunked raw responses | `just test` |
| Time-controlled | `tokio::time::pause/advance` | heartbeat, backoff schedule, limiter, TTLs. No `sleep` in tests | `just test` |
| Snapshot | insta | decoded events, error Display/Debug, tracing output redaction | `just test` (review with `cargo insta review`) |
| Fuzz | cargo-fuzz | raw-frame assembler, Envelope decode wrapper, JWT decode, SSE parser | scheduled CI (nightly) |
| Differential | recorded fixtures from Python SDK + live server | same input → same bytes on the wire (see below) | `just test` (fixtures) |
| E2E live | `MEZON_E2E=1`, creds from env, a throwaway bot/clan | login, send/edit/delete, reaction, reconnect by killing the socket | manual / nightly, never on fork PRs |
| Mutation | cargo-mutants on `socket/`, `message/` | tests actually fail when logic breaks | on demand before milestone exit |

## Fixtures (differential testing)
`crates/mezon-sdk/tests/fixtures/<area>/<case>.{bin,json}`: byte-exact captures of frames the Python SDK sends/receives for the same operation
(a capture harness is added in M2: run the Python SDK against the mock server and dump frames).
Rule: a Rust encoder test asserts *byte equality* with the Python-produced frame (modulo cid), a decoder test asserts the typed result.
Where Python is wrong (W-list), the fixture comes from the live server and the divergence is noted in the parity matrix.

## Mock server (tests/support)
Scriptable: `expect(op).respond(frame)`, `push(event)`, `drop_connection()`, `delay(d)`, `chunked(cid, bytes, n)`. Records all received envelopes for assertions.
It is the main tool for reconnect/backoff/heartbeat tests and must be written in M2 before the supervisor.

## Rules
1. Protocol/state logic: test first. 2. No test depends on wall-clock sleeps or the public internet (except E2E). 3. Every fixed bug adds a regression test named `regression_<issue>`.
4. `nextest` `retries = 0`; a flaky test is a bug. 5. Coverage is a signal, not a goal: codec ≥ 95%, workspace ≥ 80% (gating from M3).
6. Doctests are part of the API contract and run in CI (`cargo test --doc`).

## Live tests

`tests/e2e.rs` (smoke) and `tests/e2e_full.rs` (every public operation) run only with `MEZON_E2E=1`.
`e2e_full` writes PASS / FAIL / SKIP / MISS per operation to `target/tmp/e2e-report.txt`; its module docs list
the environment variables, including the opt-in ones that leave traces or move tokens.
