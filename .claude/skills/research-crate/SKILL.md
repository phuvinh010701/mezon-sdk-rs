---
name: research-crate
description: Evaluate, choose, add or upgrade a Rust dependency for mezon-sdk-rs using current evidence rather than remembered versions. Use whenever a crate is about to be added/upgraded or a library choice is being made.
---

Follow `docs/06-research-protocol.md` exactly:
1. `just crate <name>` for each candidate (parallelise with subagents for ≥ 3 candidates).
2. Read changelog/releases and docs.rs for the exact API; check open soundness/maintenance issues.
3. Compare real alternatives; fail fast on licence (cargo-deny), MSRV > workspace, second TLS/crypto provider, openssl, AGPL.
4. Add to `[workspace.dependencies]` with explicit features; run `just ci`.
5. Record the row (version, date, evidence, rejected alternatives) in `docs/04-tech-stack.md`; add/supersede an ADR if architectural.
Output: a short table of candidates with the evidence link per claim, and a recommendation.
