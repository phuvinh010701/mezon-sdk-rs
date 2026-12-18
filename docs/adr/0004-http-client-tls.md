# ADR-0004: reqwest 0.13, rustls only

Status: Accepted · Date: 2026-12-18

**Decision.** reqwest 0.13 with `default-features = false` and explicit features; rustls (platform verifier by default in 0.13). `openssl`, `openssl-sys`, `native-tls` are banned by cargo-deny so cross-compilation and static builds stay simple.
**Evidence.** seanmonstar's reqwest 0.13 announcement (blog, 2025-12-30) (rustls default, `query`/`form` now opt-in features, `rustls-tls` renamed `rustls`).
**Consequences.** One `reqwest::Client` per `Client`, reused (connection pool); its lifetime tied to the SDK client (fixes W11). Custom CA support via builder option.
