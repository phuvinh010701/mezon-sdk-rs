# Architecture Decision Records

One file per decision. **Accepted** = evidence gathered and recorded. **Proposed** = direction chosen, needs the named spike before code builds on it.
Never rewrite an Accepted ADR: add a new one with `Supersedes: ADR-NNNN` and change the old status line.

- [ADR-0001](0001-workspace-and-crates.md) — Cargo workspace with generated protocol crate (Accepted)
- [ADR-0002](0002-async-runtime.md) — tokio as the only runtime (Accepted)
- [ADR-0003](0003-websocket-client.md) — tokio-tungstenite 0.30 with rustls (Proposed)
- [ADR-0004](0004-http-client-tls.md) — reqwest 0.13, rustls only (Accepted)
- [ADR-0005](0005-protobuf-strategy.md) — Use prost types on the hot path; no JSON detour (Accepted)
- [ADR-0006](0006-errors.md) — One non_exhaustive Error with ErrorKind (Accepted)
- [ADR-0007](0007-event-dispatch.md) — Typed events with bounded per-subscriber queues (Proposed)
- [ADR-0008](0008-reconnect-and-shutdown.md) — Supervisor task + backon + structured shutdown (Proposed)
- [ADR-0009](0009-rate-limiting.md) — Configurable token buckets per channel (Proposed)
- [ADR-0010](0010-cache-and-persistence.md) — Memory cache by default, SQLite opt-in (Proposed)
- [ADR-0011](0011-secrets-and-logging.md) — Secrets are opaque; URLs are redacted (Accepted)
- [ADR-0012](0012-jwt-claims.md) — Decode JWT claims by hand, never verify (Accepted)
- [ADR-0013](0013-builders-and-ids.md) — Typed IDs and builder-validated config (Proposed)
- [ADR-0014](0014-release-and-versioning.md) — release-plz, semver-checks, trusted publishing (Accepted)
