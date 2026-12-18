# ADR-0008: Supervisor task + backon + structured shutdown

Status: Proposed · Date: 2026-12-18

**Decision (proposed).** One supervisor owns the connection lifecycle (docs/02 §3). Backoff via `backon` (exponential, full jitter, cap 30 s, unlimited retries unless configured). Fatal auth errors don't retry. Pending requests fail immediately with `Error::Disconnected` on loss. `Client::shutdown()` cancels the token, closes the tracker, awaits with a deadline, and closes reqwest/SQLite handles; `Drop` only cancels (cannot await) and logs if tasks were still running.
**Verify.** `tokio::time::pause` tests for backoff schedule; tests that assert tracker emptiness; chaos test with a mock server that drops connections mid-request.
