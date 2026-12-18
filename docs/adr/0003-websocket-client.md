# ADR-0003: tokio-tungstenite 0.30 with rustls

Status: Accepted · Date: 2026-12-18

**Context.** Server speaks binary protobuf over WebSocket with an application-level ping and ≤80 msg/s outgoing.
**Decision (proposed).** tokio-tungstenite (most used, MIT, tokio-native, last release 2026-07). Throughput is irrelevant at this message rate; correctness and maintenance matter.
**Alternatives.** fastwebsockets (performance; soundness claims from a competitor's benchmark are unverified — do not cite as fact); tokio-websockets (alternative, 1.89 MSRV); yawc (AGPL, banned).
**Spike (M2).** Confirm: backpressure on `Sink::send` vs `feed`+flush (changelog mentions buffering changes), max message/frame size limits set explicitly, close handshake behaviour, TLS provider unification with reqwest. Accept the ADR when the spike's mock-server tests pass.

**Outcome (M2).** tokio-tungstenite 0.30 with explicit `WebSocketConfig` caps (message 20 MiB, frame 16 MiB), subprotocol `protobuf`, token redacted from error text. rustls provider unified on aws-lc-rs (no `ring` in the tree). A second transport, the TS SDK's "abridged" TCP+TLS framing (`socket/tcp.rs`, tokio-rustls + rustls-platform-verifier), is opt-in via `TransportKind::Tcp`; `Auto` prefers WebSocket because the Python/Go/Java SDKs use it in production, while the TS SDK prefers TCP. Both share one `Link` (bounded mpsc pair), so the connection logic is transport-agnostic.
