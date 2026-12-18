# ADR-0013: Typed IDs and builder-validated config

Status: Accepted (amended) · Date: 2026-12-18

**Decision (proposed).** `ClanId/ChannelId/UserId/MessageId(i64)` newtypes (proto type is int64). Config builder via `bon` 3.x (typed-builder as alternative; M1 spike compares generated docs & compile time). `ClientBuilder::build()` validates, performs no I/O.

**Amendment.** Builders are hand-written (no `bon`): fewer dependencies and validation lives in `build()`. IDs are `i64` newtypes accepting JSON numbers or decimal strings and serialising as strings (JS-safe).
