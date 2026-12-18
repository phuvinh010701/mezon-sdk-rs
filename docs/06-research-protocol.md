# 06 — Research protocol (mandatory)

Why: model memory of the Rust ecosystem is stale (e.g. reqwest 0.13 flipped TLS defaults in Dec 2025; tokio-tungstenite is at 0.30; edition 2024
and let-chains/async closures are stable). Wrong versions or removed APIs waste whole milestones.

## Before adding or upgrading a dependency
1. `just crate <name>` → latest stable, last release date, licence, MSRV, repository, docs.rs, RustSec links.
2. Read the **CHANGELOG / GitHub releases** between your assumed version and the latest. Note breaking changes.
3. Read docs.rs for the exact API you will call (don't write calls from memory). For protocol libs also read their issue tracker for open soundness/leak bugs.
4. Freshness: last release > 9 months → check the repo for maintenance signals and name a fallback in docs/04.
5. Compare ≥ 2 real alternatives when the choice is architectural; record rejected ones and *why* in docs/04 or an ADR.
6. Compatibility: licence passes `cargo deny check`, MSRV ≤ workspace `rust-version`, no second TLS/crypto provider, no `openssl`.
7. Record: date, version, evidence link (in the PR description and docs/04 if it is a new row).
8. Add to `[workspace.dependencies]` only; features explicit with `default-features = false` where sensible.

## Before using a pattern/technique
Search for the current (≤ 12 months) guidance; prefer official docs (rust-lang, tokio.rs, docs.rs, crates.io blog) over blog posts; label anything unverified
as such in docs. Search-engine summaries are leads, not evidence: open the source.

## Before relying on Mezon behaviour
Order of authority in docs/01 §4. If only the Python SDK says so, add a fixture or an entry in docs/08-open-questions.md.

## Tools
- `scripts/crate-info.sh <crate>`; `cargo info <crate>`; crates.io API with a descriptive User-Agent.
- `cargo deny check`, `cargo tree -d` (duplicates), `cargo hack check --feature-powerset`.
- RustSec: https://rustsec.org/packages/<crate>.html
