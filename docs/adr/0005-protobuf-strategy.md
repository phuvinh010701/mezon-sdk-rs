# ADR-0005: Use prost types on the hot path; no JSON detour

Status: Accepted · Date: 2026-12-18

**Context.** W2: protobuf → JSON → Pydantic loses type fidelity and costs CPU.
**Decision.** Socket path and RPC endpoints use prost messages directly. Ergonomic public types (`Message`, `Channel`, …) wrap or convert from prost with `From`/`TryFrom`, exposing only stable fields. JSON is only used by endpoints that really speak JSON (Q3), through serde with lenient ID deserialisation.
**Consequences.** Upstream proto additions are non-breaking for us; renames/removals show up as compile errors after `sync-proto`. Public API must not leak prost types whose layout we don't control (`#[non_exhaustive]` wrappers).

**Amendment.** The public API exposes the generated prost types directly (re-exported as `mezon_sdk::protocol`) as event payloads and request/response bodies; ergonomic wrappers (`structures`, `message`) are added where the raw types are error-prone (content JSON, UTF-16 offsets).
