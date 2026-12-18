# ADR-0009: Configurable token buckets per channel

Status: Accepted (amended) · Date: 2026-12-18

**Decision (proposed).** Separate limiters: websocket send (default 80/s from Python, to validate in Q4) and HTTP RPC (Python's global 1 req/1.25 s is suspected to be over-conservative: validate). Honour `Retry-After` on 429. Limiter wait is cancellable and counts toward the request deadline. Implementation: governor 0.10 if still maintained at M2, otherwise 40-line token bucket.

**Amendment (M2).** Hand-rolled sliding-window limiter on `tokio::time` (`socket/limiter.rs`) instead of governor: about 60 lines, testable with paused time, cancellable. Default 80 per second on the socket writer; heartbeat pings bypass it. HTTP is used only for authentication (plus one-off fallbacks), so no HTTP limiter exists.
