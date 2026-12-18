# ADR-0006: One non_exhaustive Error with ErrorKind

Status: Accepted · Date: 2026-12-18

**Decision.** `thiserror` 2.x. `pub enum Error` (`#[non_exhaustive]`) with variants per layer (`Http`, `Auth`, `Socket`, `Protocol`, `Timeout`, `Disconnected`, `RateLimited`, `InvalidInput`, `Closed`), `source()` chained, server status/code/body preserved (bounded to 4 KiB, secrets redacted), `Error::kind()` and `is_retryable()` for callers. No `anyhow`/`Box<dyn Error>` in public signatures.
**Alternatives.** snafu (context selectors add ceremony), per-module error types (callers need to match many types).
