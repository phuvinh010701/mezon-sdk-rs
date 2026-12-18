# 04 — Tech stack (verified 2026-12-18)

Versions/dates/licences/MSRV come from the crates.io API via `scripts/crate-info.sh` on the date above; toolchain from blog.rust-lang.org
search results (1.100.0 on 2026-11-12, 1.100.1 on 2026-11-27). **Re-verify before relying on a row** (docs/06). "Fresh?" flags crates whose
last release is > 9 months old.

## Language & toolchain
| Item | Choice | Evidence / reason |
|------|--------|-------------------|
| Rust | dev/CI pinned `1.100.1`; MSRV `1.90` (provisional) | Highest dependency MSRV in the chosen set is rusqlite 1.89; MSRV is verified by the `msrv` CI job, so it is a measured number, not a guess |
| Edition | 2024 (resolver 3) | Stable since 1.85; async closures, let-chains available |
| Task runner | `just` | Plain, no Rust build step (`xtask` rejected: more code than the 15 recipes it would replace) |
| Test runner | cargo-nextest 0.9.x + `cargo test --doc` | Process-per-test isolation, junit, retries off; doctests are not run by nextest |
| Supply chain | cargo-deny 0.22 (advisories, licences, bans, sources) | One tool covers RustSec + licences; cargo-audit not needed |
| API stability | cargo-semver-checks 0.52 | Gating from first publish; release-plz also invokes it |
| Release | release-plz + crates.io Trusted Publishing (OIDC) | No long-lived `CARGO_REGISTRY_TOKEN`; crates.io blocks `pull_request_target`/`workflow_run` triggers |
| Coverage | cargo-llvm-cov | llvm-tools component pinned in rust-toolchain.toml |
| Fuzz | cargo-fuzz (nightly, scheduled job) | Frame parser + mention builder targets |
| Mutation | cargo-mutants (on-demand, protocol/state modules) | Catches vacuous tests in the parts where correctness matters most |
| Spelling | typos-cli | Fast, low-noise |

## Runtime dependencies
| Concern | Choice | Version | Fresh? | Rejected / notes |
|---------|--------|---------|--------|------------------|
| Async runtime | tokio (+ tokio-util: `CancellationToken`, `TaskTracker`) | 1.54 / 0.7.20 | ok | async-std/smol: ecosystem (reqwest, tungstenite) is tokio-first |
| Protobuf | prost + prost-build + **protox** | 0.14.6 / 0.10.0 | ok | tonic not needed (no gRPC transport); `protoc`/buf install avoided via protox (verified building both protos in M0) |
| HTTP | reqwest, `default-features = false`, features `rustls`, `stream` | 0.13.5 | ok | 0.13 switched default TLS to rustls; `query`/`form` are opt-in features. hyper directly: too low-level |
| WebSocket | tokio-tungstenite + rustls | 0.30.0 | ok (Jul 2026) | fastwebsockets (perf, but unsound/spec claims from a rival's benchmark are unverified and 10–80 msg/s doesn't need it); tokio-websockets (viable, 1.89 MSRV; revisit if tungstenite buffering bites — spike Q7); yawc: **AGPL-3.0** → banned in deny.toml |
| TLS provider | rustls with ONE crypto provider chosen at M1 (aws-lc-rs default vs ring) | 0.23.49 | ok | reqwest 0.13 defaults to aws-lc; must be unified with tungstenite to avoid two providers (spike) |
| Errors | thiserror | 2.0.21 | ok | anyhow only in examples/tests; snafu: heavier for no gain here |
| Tracing | tracing | 0.1.45 | ok | `log` facade rejected: no spans/fields |
| Time-based retry | backon | 1.7.1 | ok (Dec 2026) | tower retry: pulls tower stack for 2 call sites |
| Rate limit | governor | 0.10.4 | **Dec 2025 (12 mo)** | hand-rolled token bucket (~40 lines) is the fallback; decide in M2 spike |
| Secrets | secrecy | 0.10.3 | **Oct 2024** | small & stable; fallback = 30-line `Secret<T>` newtype + zeroize 1.9 |
| JSON (lenient endpoints) | serde 1.0.230, serde_json 1.0.157 | ok | only for JSON-bodied endpoints; protobuf is primary |
| IDs/newtypes | none (std) | | no macro crate for 4 newtypes |
| Config builders | bon | 3.11.0 | ok | typed-builder 0.24 is an equal alternative; pick in M1, record in ADR-0013 |
| Caches | moka (in-memory, bounded, TTL) | 0.12.16 | ok | lru crate: no TTL / async-single-flight |
| SQLite (opt-in) | rusqlite (bundled) via tokio-rusqlite | 0.44.0 / 0.11.0 | ok | sqlx 0.9 (heavy, async-over-threadpool anyway); Turso/limbo crate (`turso` 0.8.x, still pre-1.0 betas) rejected for durability data |
| JWT claims | none — manual base64url decode of payload | base64 0.23 + serde_json | | jsonwebtoken 12 rejected: we never verify signatures (ADR-0012) |
| SSE | hand-written parser over `reqwest::Response::bytes_stream` | | | `eventsource-stream` last released 2022, `reqwest-eventsource` 2024: stale; format is ~60 lines |
| ed25519 (M7) | ed25519-dalek | 3.0.0 | ok (Jul 2026) | confirm against mmn-sdk Go reference |

## Dev dependencies
| Purpose | Choice | Notes |
|---------|--------|-------|
| HTTP mocking | wiremock 0.6.5 (**Aug 2025**) | httpmock 0.9 (Oct 2026) is the alternative if wiremock stalls |
| Snapshots | insta 1.49 | for decoded-event debug snapshots and error messages |
| Property tests | proptest 1.12 | mention indices, cid allocator, state machine, frame assembler |
| Mock WS server | tokio-tungstenite itself (in-process) | no extra dependency; lives in `crates/mezon-sdk/tests/support/` |
| Time control | `tokio::time::pause` (feature `test-util`) | deterministic heartbeat/backoff tests |
| Benchmarks | criterion 0.8 (only if a perf question arises) | not in M0–M6 |

## Items needing a spike before ADR acceptance
Crypto provider unification (rustls), tungstenite buffering/backpressure behaviour, governor vs hand-rolled, bon vs typed-builder,
dispatcher lag policy. Tracked in 07-roadmap per milestone.
