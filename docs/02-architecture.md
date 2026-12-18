# 02 — Architecture (target)

Status: design for M1–M6. Items marked *(spike)* are validated by a prototype before the ADR is Accepted.

## 1. Crates
```
mezon-protocol  prost types generated at build time from vendored .proto            (internal until M1 exit; then published)
mezon-sdk       public API: ClientBuilder, Client, events, channels/clans, http, socket, cache
mezon-mmn       (M7, optional) token transfer: ed25519 ephemeral key, ZK proof client, MMN JSON-RPC client
```
`mezon-sdk` features: `default = ["rustls"]`, `sqlite-cache`, `token` (pulls `mezon-mmn`), `ai-agent` (SSE).
Internal module layout of `mezon-sdk` (each file one responsibility):
```
config.rs  builder, defaults, validation        error.rs   Error + ErrorKind
id.rs      ClanId, ChannelId, UserId, MessageId  event.rs   Event enum + EventKind + dispatcher
http/      client, auth, rpc, error mapping      socket/    connection, supervisor, codec, raw assembler, pending, limiter
session.rs token/refresh/expiry (+ redaction)    cache/     trait + memory impl (+ sqlite)
model/     ergonomic wrappers over prost types   message/   builders: content, mentions, attachments, interactive
```

## 2. Task topology (per `Client`)
```
              +-----------------------------+
 user API --> | Client (Arc<Inner>, Clone)  |--- watch<ConnectionState>
              +-------------+---------------+
                            | commands (bounded mpsc)
                +-----------v-----------+
                |   supervisor task     |  owns state machine + backoff + CancellationToken
                +---+---------------+---+
        spawns per connection         |
        +-----------v---+     +-------v--------+
        | writer task   |     | reader task    |-- raw-frame assembler --> pending<cid, oneshot>
        | (rate limiter,|     | decode Envelope|-- cid response --------> pending
        |  bounded mpsc)|     +-------+--------+-- event ---------------> dispatcher
        +---------------+             |
                              +-------v--------+   per-subscriber bounded queues
                              | event dispatcher|--> handler tasks (TaskTracker, panic-isolated)
                              +----------------+
```
Rules: all tasks live in one `TaskTracker`; `shutdown()` cancels the token, closes the tracker, awaits it with a deadline;
no lock is held across `.await`; heartbeat is a timer inside the reader/writer pair (not a separate task that can die alone).

## 3. Connection state machine
`Idle → Connecting → Connected → (Backoff → Connecting)* → Closed`. Transitions: `connect_ok`, `connect_err(retryable)`,
`socket_lost`, `heartbeat_timeout`, `auth_expired → refresh → Connecting`, `shutdown`. Fatal errors (bad credentials, `4xx` auth)
go straight to `Closed` with the error available from `Client::closed().await`. On `Connected` after a reconnect the
supervisor re-joins previously joined clans/channels and emits `Event::Reconnected`. Property-test the transition table.

## 4. Public API sketch (illustrative, not frozen)
```rust
let client = Client::builder()
    .client_id(ClientId::new(1234)?)
    .api_key(SecretString::from(std::env::var("MEZON_API_KEY")?))
    .build()?;                                  // validates; no I/O

let mut events = client.events();               // typed stream; ordered per subscription
client.login().await?;                          // HTTP auth + websocket connect; returns when Connected

while let Some(ev) = events.next().await {
    if let Event::ChannelMessage(msg) = ev {
        if msg.sender_id == client.user_id() { continue; }
        client.channel(msg.channel_id).send(Content::text("hello")).await?;
    }
}
client.shutdown().await;
```
Also provide the Python-style `client.on::<ChannelMessage>(|msg| async move { … })` convenience, built on the same stream.

## 5. Cross-cutting
- **IDs**: `#[repr(transparent)]` newtypes over `i64` (proto type). serde accepts number or decimal string; always serialises as the form the endpoint expects.
- **Time/timeouts**: every public async fn has a deadline from config (`request_timeout`), overridable via `.timeout()`.
- **Cache**: `trait MessageStore` + bounded in-memory default (moka); entity caches (clans/channels/users) fetch-through with single-flight to avoid thundering herds.
- **Observability**: `tracing` spans `mezon.connection{attempt}`, `mezon.request{cid,kind}`; metrics are tracing events, no metrics crate in core.
- **Errors**: see ADR-0006; `Error::kind()` → `{Auth, Network, Timeout, Disconnected, Server{code}, Protocol, RateLimited, InvalidInput, Closed}`.
