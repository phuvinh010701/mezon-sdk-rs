# AGENTS.md — mezon-sdk-rs

Rust port of [mezon-sdk-python](https://github.com/phuvinh010701/mezon-sdk-python) (itself a port of the
TypeScript SDK in `mezonai/mezon-js/packages/mezon-sdk`). Goal: a **correct, idiomatic, production-grade**
async SDK for building bots on Mezon — not a line-by-line translation. Status: **pre-alpha, M0 (harness) done**
(see `docs/07-roadmap.md`).

## Non-negotiables

1. **Do not trust remembered crate versions or APIs.** Your training data is older than the crates in this repo
   (Rust 1.100, reqwest 0.13, tokio-tungstenite 0.30, prost 0.14, rusqlite 0.44 …). Before using or upgrading any
   dependency follow `docs/06-research-protocol.md` (`just crate <name>`, then read docs.rs/changelog).
2. **Wire truth beats Python.** Behaviour is defined by `crates/mezon-protocol/proto/*.proto`, `docs/03-protocol.md`
   and captured fixtures — not by what the Python code happens to do. Python bugs are listed in
   `docs/01-python-sdk-analysis.md`; do not port them. Record every intentional divergence in `docs/parity/matrix.md`.
3. **Done = `just ci` is green** (fmt, clippy -D warnings, nextest + doctests, rustdoc -D warnings, cargo-deny, typos).
   Paste the tail of its output when you claim completion. Never claim a test passes without running it.
4. **Tests first for protocol/state logic** (framing, cid correlation, reconnect, rate limit). Use the fixtures and
   mock-server approach in `docs/05-testing-strategy.md`.
5. **Library hygiene**: no `unwrap/expect/panic/todo/println` in non-test code (lint-enforced), `#![forbid(unsafe_code)]`,
   no `anyhow`, no global state, no logging config, tokens/api keys never in logs or `Debug` output.

## Layout

```
crates/mezon-protocol   generated prost types (build.rs + protox; proto vendored, commit in PROTO_LOCK)
crates/mezon-sdk        the public SDK (client, socket, http, events, cache)   [planned: mezon-mmn for token/zk]
docs/                   charter, analysis, architecture, protocol, tech stack, ADRs, testing, roadmap, parity matrix
scripts/                crate-info.sh (dependency research), sync-proto.sh
.claude/                hooks (rustfmt on edit), skills: verify, research-crate, port-module, sync-proto
```

## Commands (use `just`, not ad-hoc cargo invocations)

| Task | Command |
|------|---------|
| fast typecheck | `just check` |
| everything CI runs | `just ci` |
| one test | `cargo nextest run -p mezon-sdk <filter>` |
| feature matrix / semver / coverage | `just hack` / `just semver` / `just coverage` |
| research a dependency | `just crate <name>` |
| refresh protocol | `just sync-proto` |

Toolchain pinned in `rust-toolchain.toml` (rustup is keg-only on this Mac: `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`).

## Conventions

- Edition 2024, MSRV in `Cargo.toml` (`workspace.package.rust-version`). Dependencies only via `[workspace.dependencies]`.
- Public API: `#[non_exhaustive]` on enums/config/error types, builders for configs, newtype IDs, `Result<T, mezon_sdk::Error>`.
  Anything public needs rustdoc with a compiling example. API changes are checked by `cargo semver-checks`.
- Async: tokio only. Every spawned task is owned by a `TaskTracker` and stops on a `CancellationToken`; channels are
  bounded; never hold a lock across `.await`; no detached `tokio::spawn` (ADR-0007/0008).
- Tracing: `tracing` macros with structured fields; spans per connection/request; never install a subscriber in the library.
- Branches: work on `dev`; CI fast-forwards `main` (docs/releasing.md). Never commit to `main`.
- Commits: Conventional Commits (`feat(socket): …`), consumed by release-plz.
- Docs language: English. Keep ADRs short; supersede instead of editing history.

## Where to look first

- Porting a Python module → skill `port-module`; start from `docs/parity/matrix.md`.
- Adding/upgrading a crate → skill `research-crate`.
- Protocol questions → `docs/03-protocol.md`, then `mezon-js/packages/mezon-sdk` (reference impl) and the Go/Java SDKs under `mezonai/`.
- Unknowns that block work → `docs/08-open-questions.md` (add to it rather than guessing).
