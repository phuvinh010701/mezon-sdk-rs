# ADR-0011: Secrets are opaque; URLs are redacted

Status: Accepted · Date: 2026-12-18

**Context.** W8: token embedded in the websocket URL is logged by Python.
**Decision.** `api_key`, `token`, `refresh_token`, `id_token` use `secrecy::SecretString` (or the 30-line fallback). `Debug` prints `[REDACTED]`. A single `redact_url()` is used for any URL in logs/errors; the websocket URL never appears in tracing fields. Tests capture tracing output at TRACE and assert no token substring.
