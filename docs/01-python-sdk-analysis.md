# 01 — Python SDK analysis

Source: `mezon-sdk-python` at commit `0a92940` (v1.8.3), ~16k lines incl. ~1.1k lines generated protobuf.
Findings below were read from the code unless marked *(from git log)*. Each weakness maps to a Rust countermeasure
that tests must prove.

## 1. Inventory (what must be ported)
| Area | Python | Notes |
|------|--------|-------|
| Entry point | `mezon/client.py` `MezonClient` (1542 lines) | login, managers wiring, ~40 `on_*` handler registrations, send_token, AI-agent SSE, reconnect |
| HTTP | `mezon/api/mezon_api.py` | 1 REST (authenticate) + 10 protobuf RPC endpoints (`/mezon.api.Mezon/*`) + play-media |
| Realtime | `mezon/socket/default_socket.py` (1233) | join/leave, write/update/remove message, reactions, ephemeral, typing, last seen/pin, voice, status, ~10 query-over-socket calls |
| Message building | `socket/message_builder.py` | mentions (s/e indices), attachments, refs, ephemeral, reactions |
| Models | `models.py` (1716) | hand-written Pydantic mirrors of protobuf messages |
| Structures | `structures/*` | Clan, TextChannel, User, Message, ButtonBuilder, InteractiveMessage |
| Managers | `managers/*` | session, socket, channel, event, cache (LRU-ish, max 1000) |
| Persistence | `messages/db.py` | SQLite message cache (aiosqlite), on by default |
| Tokens | `mmn` package (PyPI `mmn-sdk`) | ephemeral keypair, address from user id, ZK proof, nonce, signed tx |
| AI agent | client.py SSE methods | `connect_ai_agent_sse`, 4 agent events |
| Utilities | logger, helpers, rate-limit constants | |

Full capability list with Rust status: [parity/matrix.md](parity/matrix.md).

## 2. Weaknesses → Rust response
| ID | Weakness (evidence) | Rust countermeasure |
|----|---------------------|---------------------|
| W1 | **God objects.** `client.py` 1542, `models.py` 1716, `default_socket.py` 1233 lines mix auth, wiring, events, cache, reconnect, tokens. | Crate/module boundaries in docs/02; ≤ ~400 lines per module guideline; token/zk behind a feature. |
| W2 | **Lossy double conversion.** Protobuf → JSON dict (`json_format.MessageToDict`) → Pydantic (`protobuf_to_pydantic`). proto3 JSON renders int64 as strings, hence `str \| int` IDs everywhere *(git log 94303de)*. | Use prost types directly on the socket path (IDs are `int64` in the proto: 158 id fields, 0 strings in realtime.proto). Newtype IDs; JSON-only endpoints use a lenient serde deserializer accepting number-or-string. |
| W3 | **Fire-and-forget events.** Each envelope → `asyncio.create_task(emit)`; unbounded concurrency, no ordering, handler errors only logged. | Typed `Event` enum; bounded per-subscriber queues; defined ordering and lag policy; panic isolation; errors surfaced via `Event::HandlerError` hook (ADR-0007). |
| W4 | **Sync callbacks run via `asyncio.to_thread`** on the default pool. | Handlers are async fns/closures only; blocking work is the caller's `spawn_blocking`. |
| W5 | **Pending requests not failed on disconnect**; a cancelled future is reported as `TimeoutError`. | Pending map is drained with `Error::Disconnected` on socket loss; timeouts and cancellation are distinct errors. |
| W6 | **Reconnect by flags + callbacks** (`_is_hard_disconnect`, `asyncio.current_task()` stored as reconnect task); heartbeat task exits after one failure and relies on callbacks. | One supervisor task owning a state machine (`Connecting/Connected/Backoff/Closed`), observable via `watch`; backoff with jitter (ADR-0008). |
| W7 | **Raw chunk reassembly** keeps partial streams until the *next raw packet* triggers eviction; no size cap. | Assembler with max bytes + max age enforced by a timer; fuzz target. |
| W8 | **Token leaks.** Full ws URL including `token=` is logged at DEBUG (`websocket_adapter.connect`); session objects are plain. | `secrecy`-wrapped secrets, redacting `Debug`, URL redaction helper, test that asserts no token in tracing output (ADR-0011). |
| W9 | **Untyped errors.** `raise Exception("Socket connection has not been established yet.")`; `raise_for_status()` discards server error bodies. | `thiserror` taxonomy with `kind()`, retryability, server code + body preserved (ADR-0006). |
| W10 | **Coarse throttling.** HTTP: one global limiter of 1 req / 1.25 s for *all* RPCs; socket: 80 msg/s. No `429`/`Retry-After` handling seen. | Per-purpose limiters (governor) configurable from builder, honouring `Retry-After`; defaults to be validated against the live server (open question Q4). |
| W11 | **Lifecycle by convention** — fixes for leaked aiohttp sessions and un-closed SQLite/loop *(git log 07bdd8d, 94903de)*. | RAII + `Client::shutdown().await`; tests assert no live tasks/handles remain. |
| W12 | **Generated code committed and unpinned**; `compile-proto-python` pulls sibling `../mezon-protocol` `main`. | Proto vendored with commit in `PROTO_LOCK`; code generated at build time by `protox` (no `protoc`, no checked-in generated code). |
| W13 | **Hand-built message construction bugs** — mention `s/e` index computed wrongly for multiple mentions *(git log 8096252)*. | Property tests (proptest) on the message/mention builder with UTF-8/UTF-16 index semantics pinned by fixtures (Q6). |
| W14 | **Hidden side effects:** SQLite cache under `./mezon-cache` enabled by default. | Memory cache by default; SQLite is an opt-in feature + explicit path (ADR-0010). |
| W15 | **Eager heavyweight login:** `login()` always computes a ZK proof via an external service even for bots that never send tokens. | `mezon-mmn` / `token` feature, lazily initialised on first `send_token`. |
| W16 | **Observability** = optional stdlib logging config in the constructor. | `tracing` spans/fields only; subscriber is the app's job. |

## 3. Things Python gets right (keep)
Async-first API, events by name with default internal handlers (cache upkeep), builder helpers for interactive
messages (buttons/forms), message cache with fetch-through (`get` vs `fetch`), env-free construction.

## 4. Reference hierarchy for behaviour
1. `.proto` files (vendored) 2. live server behaviour (captured fixtures) 3. TypeScript `mezon-sdk` (original) 4. Go/Java SDKs
5. Python SDK. When 3–5 disagree with 1–2, 1–2 win; record in the parity matrix.
