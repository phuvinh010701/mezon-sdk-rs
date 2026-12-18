# ADR-0002: tokio as the only runtime

Status: Accepted · Date: 2026-12-18

**Decision.** tokio 1.x with `tokio-util` (`CancellationToken`, `TaskTracker`). No runtime abstraction layer. Library never creates a runtime and never blocks one.
**Alternatives.** async-std/smol (ecosystem mismatch), runtime-agnostic traits (cost without a user).
**Consequences.** Users need tokio; SQLite uses a dedicated thread via tokio-rusqlite.
