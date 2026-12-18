# SSE (AI agent), voice, streaming, WebRTC signaling, meet token, play-media

Evidence base: mezon-js `packages/mezon-sdk` v2.8.70 @ c101dcc (TS), mezon-sdk-python (`mezon/client.py`), mezon-protocol @ dfbbadb.
Paths: TS = `ref/mezon-js/packages/mezon-sdk` (abbrev. `TS:`), PY = `mezon-sdk-python`, PROTO = `ref/mezon-protocol`.
"4 ai_agent events" = 1 WebSocket envelope event (`aiagent_enabled_event`) + 3 SSE events (`room_started`, `room_ended`, `room_summary_done`).

## 1. AI-agent SSE

### 1.1 Config and URL
- Config field `agentEventUrl`; **TS default `https://agent-dashboard.nccsoft.vn/`** (TS:src/mezon-client/client/MezonClientCore.ts:57,106). **PY default is `None`** and `connect_ai_agent_sse` raises `ValueError` if unset (PY client.py:129,323-324). DECISION: Rust `ClientConfig::agent_event_url: Option<Url>`, default = TS default value (TS is the newer reference, PY docs say "optional"). Confidence medium (default host is an NCC-internal dashboard; make it overridable and document it).
- Path is fixed `api/sse/metadata` (TS:MezonClientCore.ts:872; PY client.py:406).
- URL build (TS:sse_manager.ts:112-142): strip ONE trailing `/` from base; append `/` + path with leading `/` stripped; then `?appid=<encodeURIComponent(appId)>` then `&token=<encodeURIComponent(token)>`, then any extra query params. Secret is in the URL query (no Authorization header). PY (client.py:322-329) builds the same: `{base.rstrip("/")}/{path.lstrip("/")}?appid=<client_id>&token=<api_key>` (urlencode). Test vector: `https://agent.example.com/api/sse/metadata?appid=1&token=key` (PY tests/unit/test_client_helpers.py:28).
- Values: `appid` = bot id (`clientId`, decimal string), `token` = the bot **API key** (`this.token`, i.e. NOT the session JWT) (TS:MezonClientCore.ts:171-176; PY client.py:327). Constructor throws if appId or token empty (TS:sse_manager.ts:40-41).
- DECISION: Rust builds with `url::Url` (`path_segments`/`query_pairs_mut`) and stores token in `secrecy::SecretString`; `Debug`/error output must never print the URL (see 1.5). Percent-encoding: `form_urlencoded` encodes space as `+`, JS `encodeURIComponent` as `%20`; both accepted by servers, use `%20` (RFC 3986) to match TS. Confidence high.

### 1.2 Request headers
- TS in Node uses the `eventsource` ^2.0.2 package (TS:package.json:52; sse_manager.ts:152-155) with `headers: config.headers ?? {}` (default empty); that library itself sends `Accept: text/event-stream`, `Cache-Control: no-cache`, and `Last-Event-ID` on its own reconnects. The browser branch (`new EventSource(url)`, line 163) ignores custom headers.
- PY sends only `Accept: text/event-stream` (client.py:360), GET.
- DECISION: GET with `Accept: text/event-stream`, `Cache-Control: no-cache`, optional user headers (`SseConfig.headers`); no Authorization header. Do NOT send `Last-Event-ID` (manager recreates the stream itself, TS:sse_manager.ts:288-295, no id replay). HTTP/1.1 is fine; do not set a total request timeout (see 1.6 PY bug). Confidence high.

### 1.3 SSE wire parsing
Standard WHATWG parsing is required; PY's hand-rolled parser (client.py:372-402) deviates: it `.strip()`s the whole line (trims data whitespace), takes `data:` via `lstrip()` (spec: remove exactly one leading space), does not treat `\r` alone as EOL, ignores `retry:`, and parses ALL named events. DECISION: use `eventsource-stream` (parser over `reqwest` byte stream) or an equivalent spec-compliant parser; ADR to pin crate via `research-crate` skill. Confidence high.

Event-name semantics (critical): TS uses `es.onmessage`, which per WHATWG fires **only for events without an `event:` field (or `event: message`)** (TS:sse_manager.ts:187-191). Only the named event `disconnect` is separately listened (lines 198-203). Therefore:
- Agent payloads are default (unnamed) `message` events whose `data` is JSON.
- Named `disconnect` event: `data` is JSON `{"message":"Duplicate connection from same appid"}` (or plain text). Server then closes the stream. Remember the reason (JSON `.message` trimmed, else raw trimmed, else none) and use it as the next error message if the transport error carries no status/message (TS:sse_manager.ts:206-218, 229-244; test tests/unit/reconnect-and-sse.spec.ts:372-412).
- Named `connected` event with `data: {"connection_id":"c1"}` appears in the TS test server (spec.ts:~316), and comment keepalive `: ok` (spec.ts:~242). Evidence is test fixtures only (server source not available); TS ignores `connected`. DECISION: ignore `connected` and comments; ignore any other named event (log at `trace`). Confidence medium on server names.
- DECISION: dispatch to the agent decoder only when event name is empty or `message` (exact TS parity; PY over-dispatches but is harmless because non-`event_type` JSON returns early).

### 1.4 Event payloads (JSON, snake_case; TS:src/interfaces/client.ts:931-962, PY models.py:1575-1626)
```
RoomInfo               { "room_id": string, "room_name": string }
RoomMetadataEvent      { "event_id": string, "event_type": string, "timestamp": string /*ISO-8601*/,
                         "room": RoomInfo, "metadata": object /* free-form, default {} */ }
```
`event_type` -> internal routing key -> public event (TS:MezonClientCore.ts:201-228, enum.ts:51-55,140-146; PY enum.py:61-80,155-161):

| SSE `event_type` | internal key / public `Events` value | TS handler | payload type |
|---|---|---|---|
| `room_started` | `session_started` | `onAIAgentSessionStarted` | AIAgentSessionStartedEvent |
| `room_ended` | `session_ended` | `onAIAgentSessionEnded` | AIAgentSessionEndedEvent |
| `room_summary_done` | `room_summary_done` | `onAIAgentSessionSummaryDone` | AIAgentSessionSummaryDoneEvent |
| (WebSocket, not SSE) | `aiagent_enabled_event` | `onAIAgentEnableEvent` | AIAgentEnabledEvent |

Rules: parse `data` as JSON; on parse failure log error and drop (TS logs raw data; PY warns); if no `event_type` -> drop; unknown `event_type` -> drop silently. TS does NOT validate fields; PY validates with pydantic (strict: missing `room`/`event_id` raises ValidationError inside the dispatcher). DECISION: Rust `#[derive(Deserialize)] struct RoomMetadataEvent { event_id: String, event_type: String, timestamp: String, room: RoomInfo, #[serde(default)] metadata: serde_json::Map<String, Value> }`; keep `timestamp` as String (also offer parsed `time` crate accessor, ISO string format unverified); unknown fields ignored; a validation failure drops the event with a `warn` (never kill the stream). Expose as one enum `AgentEvent::{SessionStarted, SessionEnded, SessionSummaryDone}` mapped into the SDK's Event enum (ADR 0007). Confidence high on shape; medium on timestamp format (no fixture with a real server payload exists).

WebSocket `aiagent_enabled_event` (PROTO realtime.proto:1586-1591): `int64 clan_id=1; int64 channel_id=2; string room_name=3; bool enabled=4;` Envelope field `aiagent_enabled_event = 94` (realtime.proto:219). **TS interface `AiAgentEnabledEvent` (TS:interfaces/socket.ts:~366) omits `room_name`: drift. DECISION: follow the proto (include `room_name`).** Dispatch name `aiagent_enabled_event` is the proto field name (TS dispatches by iterating InternalEventsSocket values and testing `message[fieldName]`, socket.ts:465-478).

### 1.5 Reconnect / lifecycle (TS:sse_manager.ts, authoritative; PY has NONE)
Defaults as wired by core: `autoReconnect=true, reconnectDelay=3000ms, maxReconnectAttempts=0 (unlimited)` (MezonClientCore.ts:171-176; asserted by spec.ts:219-223). Class defaults if unspecified: delay 3000, max 5.
- `connect(path, query)`: clears pending reconnect timer; closes existing stream; `isManualClose=false`; `attempts=0`; stores path/query; opens. **Calling connect during backoff cancels the timer and opens a single new connection (no duplicate-connection storm)** (spec.ts:291-370; server kicks duplicates with `disconnect` "Duplicate connection from same appid", so one connection per appid is a hard requirement).
- `onopen`: if attempts>0 emit `sse_reconnected` **then** always emit `sse_open`; reset attempts=0 and disconnect reason.
- `onerror` / construct failure: emit `sse_error {message, error, timestamp}` exactly once per failure, then if `!manualClose && autoReconnect && (max==0 || attempts<max)` schedule reconnect else if not manual -> `close()` (emits `sse_close`).
- Backoff: `delay = min(base * 2^attempts, 30000) + rand[0,1000)` ms with `attempts` read BEFORE increment (so 3 s, 6 s, 12 s, 24 s, 30 s, 30 s ... each + jitter); then `attempts++`; emit `sse_reconnecting {attempt, maxAttempts, delay}`; timer rebuilds URL from stored path/query and recreates the stream (sse_manager.ts:272-302). Test: 6 consecutive HTTP 503 then success -> 7 requests, 6 `sse_error`, first message `"status=503 Service Unavailable"` (spec.ts:227-289).
- Error message format: `"status=<n> <message>"` pieces joined with space (omit missing), else the last `disconnect` reason, else `"SSE connection error"`; then regex `([?&]token=)[^&\s]+` -> `$1[REDACTED]` (case-insens.) (sse_manager.ts:229-244). Token must never appear in any error/log string (spec.ts:~283).
- `close()`: sets manual flag, clears timer, closes stream, emits `sse_close` only if a stream existed. `isConnected` = readyState OPEN(1); `isReconnecting` = timer pending OR readyState CONNECTING(0); CLOSED=2 (enum.ts:168-172).
- Re-login coupling: `initManager` (run on every login/session refresh) closes the old manager, builds a new one, and **auto-reconnects SSE if `connectMezonAgentSSE()` was called earlier** (flag `_agentSseConnected`) (MezonClientCore.ts:78,184-195; spec.ts:191-217). `login()` failure calls `_disconnectMezonAgentSSE` (flag false + close) (line 285, 878-881). Gateway socket outage must not kill SSE (spec.ts:107).
- Lifecycle events (SSEEvents, enum.ts:153-166; PY enum.py:214-222): `sse_open`, `sse_message`, `sse_error`, `sse_close`, `sse_reconnecting`, `sse_reconnected`. Payload of `sse_message` = `SSEMessage{id?, event?, data:String, timestamp: ms}` (TS `event` is always undefined because onmessage; id=lastEventId).

DECISION (Rust): module `mezon-sdk::agent_sse` with a supervisor task (tokio) owning a `CancellationToken`: loop { connect -> stream parse -> on end/err emit error & sleep backoff } . Use `reqwest` (rustls) streaming `bytes_stream()` + spec parser; add an idle watchdog (no bytes, including comments, for 90 s => reconnect; server keepalive cadence unknown, make configurable; TS has none, so it relies on TCP). Backoff exactly as above with injectable RNG/clock for tests (`tokio::time::pause`). Reset attempts on successful response headers (status 200 + content-type `text/event-stream`). Treat HTTP 401/403 as retryable like TS (TS cannot distinguish) but emit `sse_error` with status; ADR may later add fail-fast. Public API: `client.connect_agent_sse()`, `client.disconnect_agent_sse()`, plus lifecycle events through the normal event dispatch. Idempotent connect (single task; second call restarts per TS semantics = cancel+replace). Confidence high.

### 1.6 Python weaknesses to fix (PY client.py:358-428)
1. aiohttp session uses `api_client.client_timeout` = `ClientTimeout(total=timeout_ms/1000)` (mezon_api.py:97; default 7000 ms) => long-lived SSE stream is cut after ~7 s total. Rust: no total timeout, only connect timeout (10 s) + idle watchdog.
2. No reconnect, no `sse_error`/`sse_reconnecting`/`sse_reconnected` emission (enum values exist but are unused); task exceptions are unobserved. Only OPEN/CLOSE emitted.
3. Token in URL can leak via `raise_for_status()` exception text/logs. Rust redacts.
4. Does not re-establish SSE after re-login; does not handle `disconnect` event; `response.content` line limit (64 KiB) can raise on long data lines; non-spec line parsing (see 1.3).
5. `connect_ai_agent_sse` no-ops if a task exists but never reports failure to caller.

## 2. Voice, streaming, WebRTC signaling (WebSocket Envelope events)

Envelope field numbers (PROTO rtapi/realtime.proto): `voice_joined_event=27`, `voice_leaved_event=28`, `voice_started_event=29`, `voice_ended_event=30`, `streaming_joined_event=53`, `streaming_leaved_event=54`, `webrtc_signaling_fwd=62`, `api_request_event=92`, `aiagent_enabled_event=94`, `stream_data=20`. Event dispatch name = proto field name (enum.ts:3-45; Rust: generated from prost oneof, ADR 0007).

Message definitions (PROTO realtime.proto lines in parens):
```
VoiceJoinedEvent (823)    clan_id i64=1, clan_name s=2, id s=3, participant s=4, user_id i64=5,
                          voice_channel_label s=6, voice_channel_id i64=7, last_screenshot s=8, peer_id i32=9
VoiceLeavedEvent (809)    id s=1, clan_id i64=2, voice_channel_id i64=3, voice_user_id i64=4, peer_id i32=5
VoiceStartedEvent (845)   id s=1, clan_id i64=2, voice_channel_id i64=3
VoiceEndedEvent (855)     id i64=1, clan_id i64=2, voice_channel_id s=3        // NOTE id/voice_channel_id types are swapped vs Started
StreamingJoinedEvent(877) clan_id i64=1, clan_name s=2, id i64=3, participant s=4, user_id i64=5,
                          streaming_channel_label s=6, streaming_channel_id i64=7, is_publisher bool=8
StreamingLeavedEvent(865) id i64=1, clan_id i64=2, streaming_channel_id s=3, streaming_user_id s=4
WebrtcSignalingFwd (334)  receiver_id i64=1, data_type i32=2, json_data s=3, channel_id i64=4, caller_id i64=5
StreamData (1151)         stream Stream=1, sender UserPresence=2, data s=3, reliable bool=4
StreamPresenceEvent(1163) stream Stream=1, joins UserPresence[]=2, leaves UserPresence[]=3
```
Note PROTO proto has `peer_id` (VoiceJoined=9, VoiceLeaved=5) and `is_publisher` which TS interfaces/socket.ts:353-387 omit (drift; TS `VoiceJoinedEvent` lacks `peer_id`). DECISION: Rust types are generated from the vendored proto (source of truth) so these fields exist. Keep the odd `VoiceEndedEvent` / `StreamingLeavedEvent` string-typed ids as in proto (prost: i64 for 64-bit ids; exposing `String` ids in the public API for snowflakes is the project's general decision, follow docs/02).

### 2.1 write_voice_joined / write_voice_leaved (bot -> server; TS:socket.ts:1197-1229; PY default_socket.py:1027-1100)
Both are plain Envelope requests with `cid`, awaited for an ack Envelope with the same `cid` that echoes the same oneof (`voice_joined_event` / `voice_leaved_event`); no `api_request_event` involved.
```
write_voice_joined(id, clan_id, clan_name, voice_channel_id, voice_channel_label, participant, last_screenshot)
  Envelope{cid, voice_joined_event{ clan_id, clan_name, id, participant, voice_channel_id, voice_channel_label, last_screenshot }}
  // user_id (5) and peer_id (9) are NOT sent by either SDK
write_voice_leaved(id, clan_id, voice_channel_id, voice_user_id)
  Envelope{cid, voice_leaved_event{ id, clan_id, voice_channel_id, voice_user_id }}   // peer_id (5) not sent
```
Returns the echoed event (`response.voice_joined_event`, `response.voice_leaved_event`); PY returns `None` when the ack lacks the field; TS returns undefined likewise. Errors: `response.code != 0` or `message.error` -> throw (TS:socket.ts:723-733). `last_screenshot` defaults to `""` in PY (required positional in TS); `participant` is a string (bot/user id as text, semantics unverified).
DECISION: Rust `socket.write_voice_joined(VoiceJoined{...}) -> Result<VoiceJoinedEvent>` and `write_voice_leaved(...) -> Result<VoiceLeavedEvent>`; ack missing the field -> `Error::Protocol` rather than silent None. Add optional `user_id`/`peer_id` as builder fields defaulting to unset (0 is omitted by proto3), because the server clearly fills them on broadcast; sending them is an unverified extension, so default unset. Confidence high on wire; medium on semantic meaning of `id` (client-generated uuid/snowflake; both SDKs pass-through).

### 2.2 Inbound events and handlers
TS `onVoiceStartedEvent/onVoiceEndedEvent/onVoiceJoinedEvent/onVoiceLeavedEvent/onStreamingJoinedEvent/onStreamingLeavedEvent/onWebrtcSignalingFwd/onAIAgentEnableEvent` (MezonClient.ts:144-186); PY `on_voice_started_event`, `on_streaming_joined_event`, `on_webrtc_signaling_fwd` etc. (client.py:1203-1260). Also exist in TS enum: `voice_join_waiting_event`, `voice_join_reviewed_event` (enum.ts:44-45; api index `ReviewVoiceJoin=225`, parity.spec.ts:77) -- out of scope for M6 unless proto confirms; track in parity matrix. Inbound events are delivered to the dispatcher unmodified (no formatter) (socket.ts:465-478).

### 2.3 WebRTC signaling forward
`WebrtcSignalingFwd{receiver_id, data_type, json_data, channel_id, caller_id}`. Both SDKs only *receive* it (TS `onWebrtcSignalingFwd`, PY `on_webrtc_signaling_fwd`); no helper to send. `data_type` constants from the Go SDK (ref/mezon-go-sdk/constants/const.go:12-15): `1=SDP_OFFER, 2=SDP_ANSWER, 3=ICE_CANDIDATE, 4=SDP_QUIT`; `json_data` carries the SDP/ICE JSON string. Go also has a bot-side handler for `JoinStreamingChannel` (socket.go:196) and sends signaling back via the Envelope field `webrtc_signaling_fwd` (62), i.e. the same message is bidirectional.
DECISION: Rust exposes the inbound event, an `enum WebrtcDataType { SdpOffer=1, SdpAnswer=2, IceCandidate=3, SdpQuit=4, Unknown(i32) }`, and a thin `socket.send_webrtc_signaling(WebrtcSignalingFwd)` (fire-and-forget Envelope, no cid expected — Go sends without waiting; confidence medium because JS/PY never send). **Do NOT implement a WebRTC media stack in the SDK**: voice media goes through LiveKit-style SFU (`GenerateMeetToken` returns `token` + `url`, 3.1), so bots use a LiveKit client crate themselves. Note in README.

### 2.4 Stream channels (GetStreamPlayback)
`GetStreamPlayback` is an `api_request_event` RPC (api_index 213; PROTO api.proto:3919-3936):
`GetStreamPlaybackRequest{ int64 channel_id=1; bool publish=2 }`, `GetStreamPlaybackResponse{ string token=1 /*bearer for whip/whep*/; string whip_url=2; string whep_url=3 /*empty if no edge, fall back to hls_url*/; string hls_url=4; int64 expires_at=5 /*unix s*/ }` (TS:api.ts:779-803, Core:620-626). Transport identical to 3.1 (normal protobuf decode, no raw fallback). DECISION: implement (M6) as `client.get_stream_playback(channel_id, publish)`; return `Result<_, Error::NoSession>` rather than `Option` (TS returns undefined without session; PY lacks it). PY does not implement GenerateMeetToken or GetStreamPlayback at all (grep of mezon/api, mezon/client.py: no match) - a parity gap Rust should close.

## 3. GenerateMeetToken (SFU access token)

### 3.1 Transport and framing
It is **not HTTP**. TS `MezonApi.generateMeetToken` (TS:src/api.ts:750-777) wraps the call in the WebSocket/TCP transport: `urlPath="/mezon.api.Mezon/GenerateMeetToken"` -> `api_name="GenerateMeetToken"`, `api_index = ApiNameEnum.GenerateMeetToken = 165` (enum positions are implicit 0-based: file line 167, minus 2; asserted TS:tests/unit/mezon-sdk-parity.spec.ts:69 and generate-meet-token.spec.ts:73-74) sent as `Envelope{cid, api_request_event{api_index:165, api_name:"GenerateMeetToken", body:<protobuf bytes>}}` (socket.ts:640-680, 735-762; ApiRequestEvent PROTO realtime.proto:286-291 also has `region i32=4`, unused by TS). Requires an open socket: `"Socket connection has not been established yet."` otherwise (api.ts:93-95). Reply Envelope `code != 0` -> error carrying `{error:{code,message}}` (spec:140-153; e.g. 403 "not a voice channel"). The `bearerToken` argument is ignored (`void bearerToken`); auth is the socket session. `MezonClientCore.generateMeetToken` returns `undefined` when no valid session (Core:612-618; spec:166). DECISION Rust: `Result<MeetToken, Error>` with `Error::NoSession` instead of undefined. Confidence high.

### 3.2 Request encoding (exact bytes)
`GenerateMeetTokenRequest` (PROTO api.proto:3303-3308): `int64 channel_id=1; string room_name=2; string metadata=3; int32 current_endpoint_id=4`.
- proto3 would omit field 4 when 0. **TS special-case: if caller passes `current_endpoint_id === 0` explicitly, append tag `0x20` + varint `0x00` (bytes `20 00`) as the LAST two bytes** (api.ts:764-770); if the field is omitted (undefined) nothing is written. Tests: omitted -> body does not contain `20 00` (spec:64-83); explicit 0 -> body ends with `20 00` and decodes to `current_endpoint_id:0` (85-103); 4 -> normal `20 04` (105-115). Reason: the server distinguishes "endpoint 0" from "unspecified" (field presence); in the proto the field is a plain proto3 int32, so server must be reading presence from the raw bytes (or proto is outdated and it is really `optional`). 
- Example body for channel `1840651530236071936`, room `voice-1`, metadata `bot;`, endpoint 0: `08 <varint(1840651530236071936)> 12 07 "voice-1" 1a 04 "bot;" 20 00`.
- DECISION: model as `current_endpoint_id: Option<i32>`; prost field declared `optional int32 current_endpoint_id = 4;` in the vendored copy for this one message (proto3 explicit presence, wire-compatible with the server since presence = tag emitted; `Some(0)` emits `20 00`, `None` emits nothing, `Some(n)` emits `20 n`). Mark the override in `PROTO_LOCK`/sync-proto patch list so regeneration keeps it. Golden-byte unit tests copy the 3 cases above. Confidence high (tests are explicit).
- `channel_id` default in TS codec is `"0"` (omitted when 0). `room_name` / `metadata` optional. `metadata` example `"bot;"` is an opaque string (semantics: participant metadata, unverified).

### 3.3 Response decoding (quirk: legacy raw JWT)
`GenerateMeetTokenResponse{ string token=1; string url=2 }` (api.proto:3316-3319; `GenerateMeetTokenExternalResponse` is a different RPC: token, guest_user_id, guest_access_token, url=4).
TS `decodeGenerateMeetTokenResponse` (api.ts:50-69; identical in mezon-js/utils.ts:5-25): first strip abridged-transport padding (`trimAbridgedPadding`, test appends 2 zero bytes: spec:117-130), then: if empty OR first byte is `0x0a` (tag 1 LEN) OR `0x12` (tag 2 LEN) -> try protobuf decode; on failure or other first byte -> treat whole payload as UTF-8 **raw JWT** and return `{token: <utf8>, url: ""}` (spec:131-138: bytes of `eyJhbGciOiJIUzI1NiJ9.payload.sig`). Empty body (`emptyAs`) -> `{token:"", url:""}`. JWTs begin with `eyJ` (0x65) so they cannot be mistaken for 0x0a/0x12.
DECISION: implement exactly this heuristic in `mezon-sdk` (not generated code); fuzz test: random bytes never panic. If decoded `token` is empty return `Error::EmptyMeetToken`. Confidence high.

### 3.4 Public API
`client.generate_meet_token(GenerateMeetTokenRequest{channel_id, room_name: Option, metadata: Option, current_endpoint_id: Option<i32>}) -> Result<MeetToken{token, url}>`; `url` is the SFU websocket URL, e.g. `wss://sfu.mezon.test/ws` (test fixture). Retry policy: none inside (idempotent but token short-lived; caller decides). Timeout = the client's api timeout (default 7000 ms in both SDKs, Core:54).

## 4. Play media (HTTP, not socket)
- TS `MezonApi.playMedia` (api.ts:959-985) = `POST https://stn.mezon.ai/api/playmedia` (**hard-coded absolute URL**; PY mezon_api.py:709 same). Go SDK constant is `StnBasePath = "stn.mezon.vn"` (ref/mezon-go-sdk/constants/const.go:5) - different TLD, unverified which is current.
- Request: JSON body (key order irrelevant) `{"room_name": <channel.meeting_code>, "participant_identity": string, "participant_name": string, "url": string, "name": string}`; header `Authorization: Bearer <session JWT>` (note: session token, not api key); TS also sends `Accept: application/proto` and `Content-Type: application/proto` due to `buildFetchOptions` defaults (utils.ts:12-18) even though the body is JSON (a TS quirk); PY sends `application/json` both (build_headers default, api/utils.py:43-46). Server evidently accepts the JSON, so send `Content-Type: application/json`, `Accept: application/json`.
- Response: TS `handleResponse` -> non-2xx => Error `Request failed with status N text`; 204 => `{}`; else `res.json()` (api.ts:~176-205). Response schema unknown (no fixture/doc anywhere) => Rust returns `serde_json::Value`. 
- Channel-level wrapper (TS:structures/TextChannel.ts:286-317): requires non-empty `meeting_code` of the channel (taken from channel desc `meeting_code`), else returns `{error:"Channel not voice channel."}` (value, not exception); ensures valid session first; missing token => `{error:"Token not found."}`. Rust: return typed errors `Error::NotVoiceChannel`, `Error::NoSession` instead of error-in-value.
- DECISION (answers docs/08 Q8): endpoint is "current" per both the newest TS (2.8.70, Dec 2026) and PY; make base configurable: `ClientConfig::media_api_url` default `https://stn.mezon.ai` with path `/api/playmedia`. Confidence medium-high that it works (two SDKs agree and TS is actively maintained); the `.vn` Go constant is probably older/regional. Mark integration test `#[ignore]` live-only. Rate-limit through the shared HTTP limiter (TS uses `rateLimitFetch` GLOBAL_LIMITER, default queue delay; ADR 0009).

## 5. Implementation checklist for M6 (derived)
1. `agent_sse` module + golden tests: URL builder, SSE parse (incl. `disconnect`, `: ok`, CRLF), error redaction, backoff schedule (3,6,12,24,30,30 s + jitter in [0,1) s), duplicate-connect idempotence, re-login restart, 6x503 recovery, `disconnect` reason message, 3 event_type routings, unknown/invalid JSON drops. Mock server: `wiremock`/`axum` test server streaming chunks (split mid-line to test buffering).
2. Envelope helpers `write_voice_joined/leaved` with ack parsing; golden bytes via prost.
3. `generate_meet_token` with presence-aware field 4, raw-JWT fallback, api_index 165 constant guarded by the generated api-name table (assert `GenerateMeetToken==165`, `GetStreamPlayback==213`, `ReviewVoiceJoin==225` in a parity test).
4. `get_stream_playback`, `play_media` (configurable URL).
5. Inbound event structs from vendored proto, including `peer_id`, `is_publisher`, `room_name`.
6. Docs/ADR: update docs/03-protocol.md "AI-agent SSE" section from 1.x; close Q8 with the decision in section 4.

## 6. Residual unknowns (cannot be resolved from the repos; record in docs/08)
- Real server SSE keepalive interval and whether `connected`/`disconnect` are the full set of named events (inferred from TS tests only).
- Exact `timestamp` format and `metadata` keys of agent events; `participant` and `id` semantics in voice-joined; response body of playmedia.
- Whether the server actually requires explicit `current_endpoint_id=0` presence (test shows the SDK does it; reason undocumented).
- `agent-dashboard.nccsoft.vn` as long-term default host.
