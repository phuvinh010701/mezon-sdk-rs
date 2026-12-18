# ADR-0007: Typed events with bounded per-subscriber queues

Status: Accepted (amended) · Date: 2026-12-18

**Context.** W3/W4: unbounded task spawn per event, no ordering, thread-pool callbacks.
**Decision (proposed).** `enum Event` (non_exhaustive). `client.events()` returns an independent subscription backed by a bounded mpsc (default 1024). Delivery to one subscription is in-order. On overflow the *oldest* event is dropped and the subscriber gets `Event::Lagged { skipped }` plus a `tracing::warn!` (never block the socket reader: blocking would stall pong handling and cause heartbeat timeouts). `client.on::<T>(handler)` spawns one task per handler (not per event), runs handlers sequentially, catches panics (`JoinHandle` error → `Event::HandlerPanicked`), and runs under the client `TaskTracker`.
**Spike (M3).** Load test with a slow handler; validate lag policy and make it configurable (`Block` | `DropOldest`).

**Amendment (M3).** Delivery uses one `tokio::sync::broadcast` channel (capacity `SocketConfig::event_capacity`, default 1024) instead of per-subscriber mpsc queues: a slow subscriber gets `Event::Lagged { skipped }` and the reader is never blocked. Payloads are `Arc<prost type>` so cloning is cheap. `Client::on_event` runs one task per handler, sequentially, catching panics (logged, handler continues), under the client `TaskTracker`. `Event::HandlerPanicked` was dropped: a panic is a bug in user code and is reported through `tracing::error!`.
