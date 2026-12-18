# 08 — Open questions & risks

Answer these (or record the decision) before the milestone named. Add new ones here instead of guessing in code.

| # | Question | Needed by | How to resolve |
|---|----------|-----------|----------------|
| Q1 | No live credentials/environment are documented for tests. Which clan/bot can be used for E2E; is there a staging gateway? | M1 | Ask Mezon maintainers |
| Q2 | MMN/ZK token flow is specified only by the external `mmn-sdk` packages. Is the Go/TS reference complete, are there test vectors, a test network? | M7 | Read `mezonai/mmn-sdk/go-sdk`; ask maintainers |
| Q3 | Which RPC endpoints may answer JSON or `text/plain` instead of protobuf (Python `parse_response` special-cases them)? | M1 | Capture real responses per endpoint |
| Q4 | Real server rate limits (ws and HTTP). Python uses 80 msg/s ws and 1 req/1.25 s HTTP; origin unknown | M2 | Mezon docs; staging probe; TS SDK |
| Q5 | cid semantics: Envelope.cid is int32, the raw frame carries u16 — behaviour past 65535? Does the server reuse cids? | M2 | TS SDK, server owners; fuzz the assembler |
| Q6 | Mention `s`/`e` offsets: UTF-16 code units (TS) vs Unicode scalars (Python)? | M3 | Fixtures from TS SDK with emoji/combining marks |
| Q7 | tungstenite 0.30 send/feed buffering and default max frame/message sizes | M2 | Spike + changelog |
| Q8 | Is `stn.mezon.ai/api/playmedia` current? | M6 | Check TS SDK |
| Q9 | Does `ws_url` from the session already carry a scheme? Python normalises to `wss://` yet the adapter prefixes another scheme | M1 | Live capture |
| Q10 | Licence of vendored proto (upstream repo has no LICENSE file; file headers say Apache-2.0) | M1 | Confirm with maintainers before publishing mezon-protocol |
| R1 | Risk: upstream proto changes without versioning | ongoing | `PROTO_LOCK`; weekly scheduled `sync-proto` PR |
| R2 | Risk: small maintainer team; scope creep from 116 + 402 proto messages | ongoing | Parity matrix drives scope; generated types wrapped only when needed |

## Resolutions (2026-12-18, decided by research; none verified against a live server)

| # | Decision |
|---|----------|
| Q1 | No credentials available. E2E tests are opt-in (`MEZON_E2E=1`); everything else runs against the mock gateway (`tests/support`). **Still open: capture real fixtures once credentials exist.** |
| Q2 | `mezonai/mmn-sdk` (TS/Go) is complete enough: `docs/research/mmn.md` has byte-exact vectors, all passing in `crates/mezon-mmn/tests/vectors.rs`. Live test network: open. |
| Q3 | Authenticate returns protobuf `Session`; RPCs run over the socket (`ApiRequestEvent`, raw frames), so JSON/text special cases only matter for the HTTP fallback, which is not implemented. |
| Q4 | 80 msg/s on the socket (TS parity, configurable); no HTTP limiter needed. |
| Q5 | cid 1..=65535, wraps, skips in-flight ids; server pushes use cid 0 (`socket/pending.rs`). |
| Q6 | UTF-16 code units, `s` inclusive, `e` exclusive (confidence about 85%; add a live fixture). |
| Q7 | Explicit `WebSocketConfig` caps; writer uses send+flush per frame (ADR-0003). |
| Q8 | Play media: `POST https://stn.mezon.ai/api/playmedia` with bearer, URL configurable (`Config::media_api_url`). |
| Q9 | Endpoints accept scheme-less or scheme-prefixed hosts; an explicit scheme wins; insecure schemes need `allow_insecure`; no silent upgrade. |
| Q10 | Licence still unconfirmed. `publish = false` was removed for the first release, so confirm before publishing by hand (docs/releasing.md). **Open.** |

New open items: (a) `GetNotificationReactMessage` has no `ApiNameEnum` index, so it cannot go over the socket (Python never implemented it either); (b) resolved: the `GET /v2/healthy/endpoint` fallback is implemented; (c) resolved: per-channel message cache in `Cache`, `Channel::send` returns a `Message`; (d) resolved: opt-in `SqliteMessageStore` (feature `sqlite-cache`). New: (e) storage failures are reported as `Error::Network { context: "message store" }` until an `Error::Storage` variant is added.
