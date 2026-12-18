# ADR-0010: Memory cache by default, SQLite opt-in

Status: Proposed · Date: 2026-12-18

**Decision (proposed).** `trait MessageStore` (async). Default: bounded in-memory (moka, TTL). Feature `sqlite-cache`: rusqlite (bundled) via tokio-rusqlite, explicit path required (no implicit `./mezon-cache`), WAL mode, schema versioned with `PRAGMA user_version`. Entity caches (clans/channels/users) are fetch-through with single-flight.
**Rejected.** sqlx (async facade over blocking IO, heavy), Turso (`turso` crate still 0.x pre-release builds on crates.io).

**Outcome (M4).** The cache is hand-written (`cache.rs`): bounded LRU + TTL, single-flight fetch-through, event-driven invalidation that wins over in-flight fetches, cleared on lag/reconnect. moka was evaluated and rejected (its `future` feature pulls about 15 crates and cannot give the event-wins guarantee). SQLite persistence is deferred past 0.1; nothing is written to disk by default (Python W14).
