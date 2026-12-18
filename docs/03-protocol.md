# 03 — Protocol facts

Confidence tags: **[proto]** read from vendored .proto · **[py]** observed in Python SDK 0a92940 · **[ts]** to confirm in TS SDK ·
**[live]** confirmed against a live server (none yet — see 08-open-questions Q1). Do not implement a [py]-only fact without a fixture.

## Defaults [py]
host `gw.mezon.ai`, port 443, TLS on, request timeout 7000 ms, MMN `https://dong.mezon.ai/mmn-api/`, ZK `https://dong.mezon.ai/zk-api/`,
play-media `https://stn.mezon.ai/api/playmedia`.

## Authentication [py]
`POST {login_url}/v2/apps/authenticate/token`, HTTP Basic `client_id:api_key`, body = protobuf `ApiAuthenticateRequest`,
`Accept: application/x-protobuf`; response protobuf `api.Session { token, refresh_token, api_url, ws_url, id_token, user_id }`.

Live divergence: `user_id` (field 4) arrives length-delimited rather than `int64`; decode leniently and fall back to the JWT `uid`.
JWT `token` carries `uid`, `exp`; the SDK decodes claims **without verifying the signature** (we have no key) — ADR-0012.
If `user_id` is absent, take `uid` from the JWT. Expiry check uses `exp` claims (token + refresh token).

## HTTP RPC [py]
Bearer token. `POST /mezon.api.Mezon/<Method>` with protobuf request/response: ListClanDescs, ListChannelDescs,
CreateChannelDesc, ListChannelDetail, ListChannelVoiceUsers, UpdateRole, ListRoles, AddQuickMenuAccess,
DeleteQuickMenuAccess, ListQuickMenuAccess. Python also accepts JSON/`text/plain` content types in some responses — see Q3.

## WebSocket [py]
URL: `{scheme}://{host}/ws?lang=en&status={true|false}&token={jwt}&format=protobuf`, subprotocol `protobuf`. The **token is in the query string**
(server requirement) → never log the URL (W8). Python disables library-level ping and sends an application `Ping` envelope every
10 s with a 10 s response timeout; failure closes the socket. Outgoing rate limit 80 msg/s (constant in Python; unverified against server, Q4).

### Frames
- Binary frames only. **Envelope** [proto]: `message Envelope { int32 cid = 1; oneof message { … } }` (116 messages in realtime.proto).
- `cid != 0` and no `error` → response resolving the pending request; `error` set → request fails; `cid == 0` → server-pushed event.
  Client allocates cids from a monotonically increasing counter starting at 1 (int32; wrap behaviour unspecified, Q5).
- **Raw API response frame** [py]: first byte `0xFF`; bytes 1..3 = cid (u16, big endian); bytes 3..7 = u32 big endian whose high 16 bits are the HTTP-like
  response code and low 16 bits the fin flag (`0xFF` = last chunk); payload starts at byte 7. Chunks for one cid are concatenated until fin.
  Triggered by `ApiRequestEvent { api_index, api_name, body }`; known indices: `UpdateChannelMessage=181`, `DeleteChannelMessage=182`.
  Note cid width differs between Envelope (int32) and raw frame (u16) — assembler must handle cid ≥ 65536 explicitly (Q5).

### Client → server operations [py] (envelope fields)
join clan/channel, leave channel, write/update/remove channel message, message reaction, ephemeral message, typing, last-seen, last-pin,
custom status, voice joined/left, status update, and read-style queries over the socket (list clan emoji/stickers, channels by user,
notification settings, hashtag DM list, duplicate clan name check). Mapping to envelope fields: see parity matrix.

### Server → client events [py]
channel_message, channel_created/updated/deleted, token_send, message_reaction, user_channel_added/removed, user_clan_removed, add_clan_user,
give_coffee, role_event, role_assign, clan_event_created, message_button_clicked, dropdown_box_selected, streaming joined/leaved, voice started/ended/joined/leaved,
webrtc_signaling_fwd, quick_menu_event, notification, ai_agent_* (4). Full list with payload types is generated into the parity matrix at M1.

## AI-agent SSE [py]
`connect_ai_agent_sse` opens an HTTP SSE stream at `agent_event_url` (optional). Event payload schema: to document in M6 from the TS SDK `sse_manager.ts`.

## Token transfer (MMN/ZK) [py]
External service `mmn-sdk` (PyPI) + Go/TS references in `mezonai/mmn-sdk`. Needs: ed25519 ephemeral keypair, address derived from user id,
ZK proof fetched with `id_token`, nonce from MMN JSON-RPC (`latest|pending`), signed transaction. Amount scaled by decimals. Specified in M7 from `mmn-sdk/go-sdk`.

## Addendum (M2, from the reference SDKs; see `docs/research/socket.md` for sources)

- **RPC transport.** Every `/mezon.api.Mezon/*` call is sent over the socket as `ApiRequestEvent { api_index, api_name, body }` (Envelope field 92); the 233-entry index table is `crates/mezon-sdk/src/socket/api_name_index.txt`. Responses are raw frames, not envelopes.
- **Raw response frame (WebSocket).** `0xFF | cid u16 BE | code u32 BE | payload` (7-byte header). `code` high 16 bits = response code (0 = success), low 16 bits = `0xFF` on the final chunk. Chunks with the same cid are concatenated (cap 16 MiB, 30 s sweep).
- **Abridged TCP+TLS** (`TransportKind::Tcp`, endpoint `tcp_url`): handshake `0xEF | len/4 | zero-padded JWT` (`0x7F` + u24 LE when len/4 ≥ 0x7F). Inbound lead bytes: `0x00` pong (3 bytes), `0xFF` raw chunk with an 11-byte header (cid u16, code u32, len u32), `0x01..=0x7E` short envelope (len = b0·4), `0x7F` extended envelope (u24 LE · 4, max 1 MiB), `0x82` WebSocket-framed event. Outbound envelopes are encoded with the **cid last**, zero-padded to 4 bytes; padding on inbound payloads is stripped by trying 0–3 trailing zeros.
- **Session fields used:** `token`, `refresh_token`, `id_token` (MMN/ZK), `ws_url`, `tcp_url`, `api_url`, `user_id`.
- **Heartbeat:** ping immediately on open, then every 15 s, 15 s timeout; **cid:** 1..=65535 wrapping, pushes use 0; **errors:** code 3 / "Must join channel before sending messages" → join and retry once.
