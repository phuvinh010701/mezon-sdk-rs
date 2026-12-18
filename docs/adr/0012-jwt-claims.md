# ADR-0012: Decode JWT claims by hand, never verify

Status: Accepted · Date: 2026-12-18

**Context.** Python decodes the session JWT with `verify_signature=False` only to read `uid`/`exp`.
**Decision.** Split on `.`, base64url-decode the payload (base64 0.23), parse with serde into `{uid, exp}`. No `jsonwebtoken` dependency (it would drag in a crypto provider to do nothing cryptographic).
**Consequence.** Tokens are treated as opaque for authorisation; the server is the only verifier. Malformed tokens produce `Error::Protocol`.
