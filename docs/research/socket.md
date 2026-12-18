# Socket / transport protocol research (Q4, Q5, Q7-relevant)

Sources (read-only clones): TS = `ref/mezon-js/packages/mezon-sdk/src` (HEAD merge c101dcc, 2026-12-17), Py = mezon-sdk-python 0a92940 (2026-08-28), proto = `crates/mezon-protocol/proto/rtapi/realtime.proto`.
Paths below are relative to TS root unless prefixed.

## 0. HEADLINE FINDING (changes the plan): TS bot SDK no longer uses WebSocket

The current TS `mezon-sdk` talks **TLS-TCP "abridged" framing**, not WebSocket. `socket.ts:18,221` defaults the adapter to `MezonNetworkAdapter` (`transport/abridged_tcp_adapter.ts`, `tls.connect` at :275); `mezon-client/manager/socket_manager.ts:9,54` builds `new MezonTransport(host, port, false, new MezonNetworkAdapter())`. `web_socket_adapter_pb.ts` is still in the tree but is NOT referenced by mezon-client (only by `mezon-light-sdk/src/socket.ts:1,143` and the browser build of mezon-js-protobuf). Python (Aug 2026) and Go/Java SDKs still use WebSocket (`mezon-go-sdk/socket.go:76`, `mezon-java-sdk .../WebSocketAdapterText.java:52`). Server (mezon-proto-server) serves both: changeset `.changeset/node-tcp-frame-reassembly.md` says the TCP socket even forwards WebSocket-framed (`0x82`) events, and `abridged-envelope-cid-last.md` says "the browser build (WebSocket) is not affected" - desktop client + Node use abridged TCP.
`api.Session` carries a new field `tcp_url = 10` (+ `session_id = 9`; `mezonprotocol/api/api.proto:793-802`, comment "abriged url"), TS selects `session.tcp_url?.trim() || session.ws_url?.trim()` (`mezon-client/client/MezonClientCore.ts:360`, `:160`). Our vendored `Session` proto must contain field 10.

**DECISION D0**: Implement a `Transport` trait with two backends sharing one `Envelope`/cid/pending-request layer: (a) `TcpAbridged` (reference-SDK parity, default when `session.tcp_url` non-empty), (b) `WebSocket` (default when only `ws_url`; proven by Py/Go/Java/light-sdk; also the easier first spike for tests). Selection configurable (`ClientConfig::transport = Auto|Tcp|WebSocket`). Confidence: **medium-high** that both are served; no live check done ([live] still unverified, Q1). Milestone M2 must therefore cover both; do WebSocket first (standard crates, loopback-testable), TCP second (small custom codec on `tokio_util::codec`).

## 1. Endpoint / URL / subprotocol

### 1a. WebSocket (Py + TS web adapter + light-sdk)
- TS `web_socket_adapter_pb.ts:151`: `${scheme}${ws_url}/ws?lang=en&status=${encodeURIComponent(createStatus)}&token=${encodeURIComponent(token)}&format=protobuf` (scheme string includes `://`). Py `socket/websocket_adapter.py:110-115`: same but **no percent-encoding** of token, `status=true|false`. Go: `status=true` fixed (`socket.go:76`). Java omits `format`.
- Subprotocol: Py sends `subprotocols=["protobuf"]` (`websocket_adapter.py:119`); TS `new WebSocket(url)` sends NONE. => server does not require it. **DECISION D1**: send `Sec-WebSocket-Protocol: protobuf` (harmless, Py-proven), percent-encode the token (JWT is URL-safe anyway; encoding is TS behavior), `lang=en`, `status=<create_status>` where TS bot passes `createStatus=true` (`socket_manager.ts:84`) -> **default status=true**. Confidence high. Never log the URL.
- `binaryType=arraybuffer`; only binary frames. Library-level WS ping disabled in Py (`ping_interval=None`); TS `ws` lib default does not ping. **D1b**: disable tungstenite-level keepalive, use app-level Ping only (respond to server WS Ping with Pong automatically, as libs do).
- ws_url normalisation (Q9): Py strips `wss://`/`ws://` prefix then re-adds scheme from `use_ssl` (`client.py:238-261`); TS passes bare `host[:port]` to the adapter. TS TCP `parseTcpUrl` (`utils/helper.ts:53-92`) accepts `host`, `host:port`, or `scheme://host[:port]` (port default **443**, 80 if scheme http/ws). **DECISION D9 (closes Q9)**: accept all three forms; if a scheme is present, honour it (`wss`/`https`->TLS, `ws`/`http`->plain, plain only if explicitly given); if bare, TLS on. Confidence medium (no live capture).

### 1b. TCP abridged (TS default)
- `tls.connect({host, port, servername: host, rejectUnauthorized: true})` (`abridged_tcp_adapter.ts:275-280`). Port from `tcp_url` (default 443 when absent, helper.ts:50 / `parseTcpUrl(defaultPort="443")`). Plain TCP not supported. Rust: tokio-rustls, webpki roots, SNI = host.
- **Handshake** (client sends once, right after TLS `secureConnect`, :290-296, `frameHandshake` :75-96): bytes `0xEF`, then the **JWT token UTF-8 bytes zero-padded to a multiple of 4** with a length prefix = len/4: if len/4 < 0x7F -> `[0xEF, len/4, ...payload]`; else `[0xEF, 0x7F, len/4 as u24 LITTLE-endian (3 bytes), ...payload]` (max 0xFFFFFF). No server reply is awaited; the SDK treats TLS-connected+handshake-written as open (:296) and starts the heartbeat immediately; server rejects by closing. Query params (`lang`, `status`, `format`) do not exist on TCP; `createStatus` is ignored (`_createStatus` unused :262).
- If the first 5 bytes of the stream read are ASCII `HTTP/` -> desync error ("server returned HTTP on the abridged TCP port", :306-312).
- TLS vs 'status': **D1c** status presence cannot be chosen on TCP; document that.

## 2. Frame formats

### 2a. Server->client on TCP (decodeFrame, abridged_tcp_adapter.ts:98-226). Dispatch on first byte `b0`:
| b0 | Meaning | Layout / consumed |
|---|---|---|
| 0x00 | **Pong** | 3 bytes: `00 | cid u16 BE`. Delivered as `{pong:{}}` with that cid (:101-108, :359-362). |
| 0xFF | **Raw API response chunk** | **11-byte header**: `FF | cid u16 BE (1..3) | code u32 BE (3..7) | payload_len u32 BE (7..11)` then payload_len bytes. `code>>>16` = response code, `code & 0xFFFF == 0xFF` = FIN flag (last chunk). Max payload_len 16 MiB (`MAX_API_RESPONSE_LENGTH = 16<<20`) else reset. |
| 0x01..0x7E | realtime Envelope, short | total = 1 + b0*4 bytes; payload = next b0*4 bytes (4-byte aligned, zero padded). |
| 0x7F | realtime Envelope, extended | `7F | len/4 u24 LITTLE-endian`; total = 4 + len/4*4; max payload 1 MiB (`MAX_REALTIME_FRAME_LENGTH = 1<<20`). |
| 0x82 | **WebSocket-framed realtime** (server forwards some events this way) | standard WS header, FIN+binary, **unmasked** (mask bit set -> reset): len7<126 header 2; 126 -> 4 (u16 BE); 127 -> 10 (high u32 must be 0, low u32 BE). Payload <= 1 MiB. Payload is a plain Envelope, OR a legacy bare `api.ChannelMessage` (no Envelope wrapper) - TS tries Envelope first (cid==0 && no event keys => not an envelope), then `api.ChannelMessage.decode` accepted iff message_id && channel_id both non-zero, re-wrapped as `Envelope{channel_message}` (:406-430). |
| other | desync | close connection ("unexpected lead byte"). |
Bytes may be split/coalesced arbitrarily: accumulate in a buffer, parse as many full frames as possible (`node-tcp-frame-reassembly.md`). Rust: a `tokio_util::codec::Decoder` with `need-more`/`reset` semantics, 1 MiB/16 MiB caps, bytes::BytesMut.
- Padding removal (realtime frames): the zero padding would break prost (tag 0). TS walks the protobuf structure (`protobufMessageLength`, `transport/protobuf_decode.ts:25-80`) and truncates at the first invalid tag (field 0, wiretype 3/4/>5) or at a clean end; then also `trimAbridgedPadding` (strip ALL trailing 0x00) with fallback to untrimmed decode (`decodeEnvelopePayload` :112-124). **D2**: since pad <= 3 bytes, decode using a structural scan that stops at the first zero tag; for raw API payloads try the full payload first, then strip 1..3 trailing zeros one at a time (stop at first successful decode), and as last resort strip all; never strip blindly (a legitimate trailing zero byte, e.g. a message ending in a varint 0, would be lost - this is exactly the server-side bug fixed by cid-last, see 2c). Confidence medium-high. Property-test it.
- Incomplete raw streams: Py drops raw streams older than 30 s (`RAW_STREAM_TIMEOUT_S = 30.0`, default_socket.py:71,305-313); TS has no timeout but caps accumulated length at 16 MiB and then fails with code `0xFFFF` (`RESPONSE_CODE_TOO_LARGE`, :54,398-401). **D2b**: do both (30 s stale sweep + 16 MiB cap -> error code 0xFFFF).

### 2b. Server->client over WebSocket (web_socket_adapter_pb.ts:37-110; Py default_socket.py:253-300)
- Each WS binary message is one frame. If `b[0]==0xFF`: **7-byte header** `FF | cid u16 BE | code u32 BE`, payload = rest of the message (no length field). code hi16 = response code, lo16 == 0xFF -> FIN. Chunks of one cid are concatenated until FIN; the FIN chunk's own payload (if any) is appended last; non-FIN chunk copied (:99-100). `RAW_HEADER_LENGTH = 7`, `CODE_LENGTH = 3`, `CODE_FIN = 0xFF` (:25-28; Py default_socket.py:53-55).
- Else: `Envelope.decode(whole message)` (no padding on WS). Py: `if envelope.cid: resolve/reject pending else emit event`.
- Not a raw frame ambiguity: a valid Envelope never starts with 0xFF (first tag would be 0x08 for cid or a field<=15 tag) -> safe. Note realtime Envelope fields >15 start with tag bytes 0x82/0x8A.. so on TCP the disambiguation is by the framing lead byte, not content.
- **Response code semantics** (resolves the "HTTP-like" doubt in docs/03): code **0 == success** (TS `if (response.code != 0) throw`, socket.ts:725,757,967,`api.ts:131`; Py `if api_response["code"] != 0: reject`, default_socket.py:222). Non-zero is an HTTP-like status (e.g. 400, 403 per changesets `sdk-stream-playback.md`, `streaming-watch.md`: "answers 400", "403 when the bot is not a member"); 0xFFFF is the local too-large marker. **D3**: `RawResponse { code: u16, body: Bytes }`; `code != 0 => Err(ApiError::Status(code))`. High confidence.
- Realtime responses carry `code=0` always (TCP adapter calls `_onMessage(cid, 0, envelope)`, :374). Failure is signalled by `Envelope.error` (sendEvent throws `message.error`, socket.ts:729-731; reject path :556-558). Error message: `{int32 code, string message, map<string,string> context}`; codes 0..7 (RUNTIME_EXCEPTION, UNRECOGNIZED_PAYLOAD, MISSING_PAYLOAD, BAD_INPUT=3, MATCH_NOT_FOUND, MATCH_JOIN_REJECTED, RUNTIME_FUNCTION_NOT_FOUND, RUNTIME_FUNCTION_EXCEPTION). TS treats `error.code===3` or message containing `"Must join channel before sending messages"` as "must join" -> joinChat then retry the send once (`socket_manager.ts:276-283,340-346`). **D3b**: replicate exactly (applies to channel_message_send and ephemeral only; not update/delete/reaction).

### 2c. Client->server on TCP (adapter.send, :508-533)
- **Ping** (`{ping:{}}` envelope): not an envelope - 3 bytes `00 | cid u16 BE`; cid must be 0..=0xFFFF (:497-506).
- **Envelope**: encoded with the cid written **LAST** (`encodeEnvelopeCidLast` :56-69): encode Envelope with cid=0 (omitted), then append tag byte `0x08` + varint(cid) (cid must be 1..=0x7FFFFFFF else normal encode). Reason (`abridged-envelope-cid-last.md`, MEZON-1370): server strips every trailing zero of an abridged frame, so an Envelope whose body ends in a real 0x00 lost it; ending with the non-zero cid varint protects it. Proto field order is irrelevant to decoders, so appending field 1 after the oneof is valid wire format. **D4**: in Rust, `prost` encodes cid first; encode manually: `let mut b = env_without_cid.encode_to_vec(); b.push(0x08); encode_varint(cid, &mut b)` (do NOT rely on prost field order). Must be property-tested against a fixture frame whose payload ends in 0x00. Confidence high for TCP; for WS use plain prost encode.
- Then zero-pad payload to multiple of 4; `len4 = len/4`; if `len4 < 0x7F`: header = 1 byte `len4`; else 4 bytes `7F | len4 u24 LE`. Max payload 1 MiB ("Realtime frame is too large"). Write queue max 8 MiB (`MAX_WRITE_QUEUE_LENGTH = 8<<20`, :53,443) -> error "TCP write queue is full."; writes serialised one at a time. **D4b**: bounded mpsc (by bytes) writer task; backpressure returns `Error::WriteQueueFull`.

## 3. cid allocation (Q5)
- TS `socket.ts:233-247`: `nextCid` starts at **1**; `generatecid()` returns current then: if `nextCid >= 65535` -> **wraps to 1** else ++ => range **1..=65535 inclusive** (u16, never 0). It does NOT skip in-flight cids (a collision silently overwrites the executor in `cIds`).
- Py `default_socket.py:98,118-127`: starts 1, increments unbounded (Python int), **no wrap** => after 65535 requests raw API responses (u16 on the wire) can never match; latent Python bug. Pings use same counter.
- Envelope.cid is int32 in proto (field 1), raw-frame/pong cid is u16, ping cid must be <= 0xFFFF (:499). Server echoes the request cid in the response (Envelope.cid for realtime responses; u16 in raw/pong). `cid==0` => server push (socket.ts:545 `cid !== 0 ? cIds[cid] : undefined`; Py `if envelope.cid:`).
- Is cid reused by server? Server only echoes. No evidence of server-side reuse/own cids on pushes (pushes have cid 0).
- **DECISION D5 (closes Q5)**: `Cid(NonZeroU16)`, allocate 1..=65535 wrapping, **skip any cid currently pending** (loop at most 65535 times, else `Error::TooManyInFlight`); on timeout the entry is removed so the cid is reusable (late responses for a removed/ reused cid are dropped; document the tiny race). Envelope.cid always <= 65535 so int32 vs u16 never diverges. High confidence.
- A pending request that gets a server-pushed Envelope with cid 0 may still be completed: TS "awaitingUpdate" matching - for `UpdateChannelMessage` the server may answer through a pushed `channel_message` or `channel_message_ack` instead of the raw response; TS matches by (message_id, channel_id) (`socket.ts:361-462`, resolved with `{code:0,message}`), and falls back to the single pending update with equal message id. **D5b**: implement as optional "update completion by push" matcher (M3), with fixtures.

## 4. Heartbeat / ping (Q4 part)
- TS: `DefaultHeartbeatTimeoutMs = 15000` (socket.ts:213), `DefaultSendTimeoutMs = 10000`, `DefaultConnectTimeoutMs = 30000`. On open, `pingPong()` runs **immediately**, awaits Pong with timeout = heartbeat timeout (15 s), on success `setTimeout(pingPong, 15 s)` (:1324-1350) => ping every ~15 s (+ RTT), response timeout 15 s. On failure: if adapter closed -> markDisconnected; else `onheartbeattimeout()` and close adapter (-> close handler -> reconnect).
- Py: `DEFAULT_HEARTBEAT_TIMEOUT_MS = 10000`: sleeps 10 s first, then ping, 10 s response timeout; failure -> callback + close (default_socket.py:68,334-370). `docs/03` text "ping every 10 s" matches Py.
- WS ping = `Envelope{cid, ping:{}}`; reply `Envelope{cid, pong:{}}` (Go also uses envelope Ping, `socket.go:144`). TCP ping = 3-byte frame (above); pong = 3-byte frame.
- **DECISION D6**: ping interval 15 s, pong timeout 15 s (TS is the newer reference and gentler on server; Py's 10 s also works - keep configurable via `HeartbeatConfig{interval, timeout}`), first ping immediately after open (TS) - doubles as connection liveness check. Missing pong => close + reconnect. Confidence medium (neither value verified against server idle timeout; TCP idle limit unknown).

## 5. Rate limits (Q4)
| Scope | TS | Py | DECISION |
|---|---|---|---|
| Outgoing socket messages | `AsyncThrottleQueue` default **80 per rolling 1000 ms window**, 10 ms poll, FIFO (`mezon-client/utils/AsyncThrottleQueue.ts`, `MAX_PER_SECSON = 80`; one instance `MezonClientCore.ts:88`); applied to message ops only (TextChannel/Message/User send, update, react, delete, DM), NOT to ping/join. | `WEBSOCKET_PB_RATE_LIMIT = 80`, period 1.0 s (`constants/rate_limit.py`), `aiolimiter.AsyncLimiter` (leaky-bucket) applied to **every** outgoing frame incl. ping/joins (`websocket_adapter.py:137`) | Sliding/leaky bucket **80/s** applied at the writer for all non-ping frames; pings bypass. Configurable. Origin of 80 unknown (client-side courtesy; no server doc found) - treat as soft client limit. Confidence medium (Q4 server limit stays unverified [live]). |
| Request/response API (HTTP + socket RPC in TS) | `RateLimiter` global, **min spacing 1024 ms** between request *starts*, strictly serial (awaits each job) (`api.ts:39-40`, `mezon-client/manager/rate-limit_manager.ts`). Only `rateLimitFetch` (authenticate etc., HTTP) uses it (api.ts:162-166,250,987); socket RPCs (`invokeMezonApi`) go straight to transport. | `AsyncLimiter(1, 1.25)` = 1 request per **1.25 s** for ALL HTTP incl. RPC (`api/mezon_api.py:69-70,98,151`) | HTTP: leaky bucket 1 req / 1024 ms for the HTTP client (auth + healthy endpoint). Socket RPC (ApiRequestEvent) subject only to the 80/s socket limiter (+ per-feature throttling). Python's 1.25 s was for HTTP RPC which no longer is the TS path. |
| Adaptive back-off | During clan init, failed clans are retried up to 5 times, each time `setApiQueueDelay(1024 + 500*attempt)` ms (socket_manager.ts:161-170); init pipeline also sleeps 1000 ms after list-clans and 50 ms between clans (:152,228). | none | Provide `ApiThrottle::set_min_interval()`; replicate the clan-init retry loop in M4. |
| Message size | content JSON length <= **4000** chars else error "message.content exceeds the allowed length" (socket_manager.ts:315-321 etc., `JSON.stringify(content).length`) | - | Enforce 4000 (count of the UTF-16 length of the JSON string as TS does? TS `.length` = UTF-16 units; **D-limit**: count UTF-16 code units for parity; document). |
| Timeouts | send 10 s default; **30 s for UpdateChannelMessage when body > 1500 bytes** (socket.ts:953-954); connect 30 s; HTTP 7 s (`DEFAULT_TIMEOUT_MS = 7000`, MezonClientCore.ts:55) | send 10 s, connect 30 s, raw stream 30 s | same as TS |

## 6. Reconnect behaviour in TS (Q4/Q5 adjacent)
Layers:
1. `MezonTransport` (socket.ts:496-613): state machine DISCONNECTED/CONNECTING/CONNECTED; concurrent `connect()` returns the same in-flight promise (:508-510); connect timeout 30 s -> reject "The socket timed out when trying to connect."; on close/error -> `markDisconnected` (:1301-1322): stop heartbeat, clear connect timer, **reject every pending cid** with "The socket disconnected before receiving a response.", fire `ondisconnect` once. `onreconnect` fires if it had connected before.
2. `SocketManager` (socket_manager.ts:241-274): `isHardDisconnect` set by `closeSocket()` (user close) -> no retry. `ondisconnect`/`onerror` -> `retriesConnect()`: single loop guard (`isRetrying`/`retryTimer`); first attempt after **5 s**, each failure doubles the interval up to **60 s** (5,10,20,40,60,60...), **unlimited attempts** (`sdk-reconnect-and-sse-lifecycle.md`), reset to 5 s on success.
3. `MezonClientCore.handleReconnectSocket` (:408-455 region, see lines 74-121 of the 335+ slice): reuse session; if expiring within 30 s -> `ensureValidSession(30)` + re-apply endpoints; `socketManager.connect(session)`; on connect failure -> `GET {loginBasePath}/v2/healthy/endpoint` with `Authorization: Bearer <session_id||token>` (rate-limited to once per 15 s, `HEALTHY_ENDPOINT_MIN_INTERVAL_MS=15000`) returning JSON `{api_url, ws_url, tcp_url, session_id}`; if endpoints changed (or 401/403 -> re-auth) retry connect once with the new endpoint (refuse https->http downgrade, `assertNoApiUrlDowngrade`). After connect: `connectSocket` = list clans (`ListClanDescs` via socket RPC), prepend pseudo-clan "0" (DMs), for each clan reloadChannels + `clan_join` (50 ms apart), retry failures up to 5x; then `initAllDmChannels`, then `clan_join{clan_id:"0", is_last_field:true}`.
4. Login retry: `waitFor2nTimeout(handleClientLogin, MAX_TIME_RETRY=10)` (exponential 2^n back-off, 10 tries).
Py: same shape, 10 attempts, 5 s initial, doubling to 60 s, then gives up (client.py:1495-1520).
**DECISION D7**: Rust `Client` runs a supervisor task: backoff 5 s*2^n capped 60 s with +-20% jitter (add jitter; TS has none), unlimited by default (`max_attempts: Option<u32>`, Py-style cap optional), `hard_disconnect` flag, single-flight, all pending requests failed with `Error::Disconnected` on drop, re-run join pipeline after reconnect, emit `Event::Reconnected`. Healthy-endpoint fallback implemented in M1/M2 (endpoint `/v2/healthy/endpoint`, min 15 s between asks). Confidence high on shape, medium on healthy-endpoint (observed only in TS).

## 7. ApiRequestEvent (Envelope field 92) and raw responses
- Proto: `message ApiRequestEvent { int32 api_index = 1; string api_name = 2; bytes body = 3; int32 region = 4; }` (realtime.proto:286-291). TS fills index, name, body (never region; region 0).
- Used for every `/mezon.api.Mezon/<Method>` RPC when the socket is open (`socket.ts:659-671`: urlPath substring after `/mezon.api.Mezon/`; `api.ts:115-150` `invokeMezonApi` throws "Socket connection has not been established yet." if socket closed). So in current TS **all RPCs travel over the socket**; only `POST /v2/apps/authenticate/token` and `GET /v2/healthy/endpoint` use HTTP. Py still posts RPCs over HTTP (`api/mezon_api.py:53-64`) - **D8: implement RPC over socket (ApiRequestEvent) as primary, HTTP `POST /mezon.api.Mezon/<M>` as fallback/when socket closed** (keep HTTP path since Py/Q3 documents it; the server accepted both historically). Confidence medium.
- Response: raw frame (cid, code, bytes) as in section 2; body is the protobuf of the method's response message (TS strips padding then decodes; empty body -> default message). Realtime-style `Envelope` responses are also possible when the server answers via an envelope (TS `ackFromUpdateResponse` handles Buffer | Envelope.channel_message_ack | Envelope.channel_message).
- The index is the **0-based position in TS `ApiNameEnum`** (constants/api_name_enum.ts; TS `enum` auto-numbering, `getApiFromPath(name)` = enum reverse lookup). Verified by script: UpdateChannelMessage=181, DeleteChannelMessage=182 (matches Py default_socket.py:58-59) and changesets: GetStreamPlayback=213 (`sdk-stream-playback.md`), LinkCDNFile=214, GetQuickReactionSetting=229, clan badge APIs 231-232 (`clan-badge-one-save.md`). **Index stability is a server contract: indexes are append-only ("so the indexes after it match the servers", streaming-watch.md)**. Total 233 entries (0..=232). **D8b**: generate `ApiName` enum + table from a vendored file `docs/parity/api_name_index.txt` via `build.rs`/codegen with a CI test asserting 181/182/213/214/229/231/232; unknown name => `Error::UnknownApi`.
- Client-side generic calls that bypass indices: `SendChannelMessage` (180) exists and TS has `sendChannelMessage()` (socket.ts:876-915: body = `ChannelMessageSend` protobuf, response = `ChannelMessageAck` protobuf, padding trimmed) but the high-level path (`SocketManager.writeChatMessage`) uses Envelope `channel_message_send` instead. Update/Delete use ApiRequestEvent (see 8).

### API_NAME_INDEX (full, 0-based, from api_name_enum.ts)
```
0=ListChannelDescs | 1=GetAccount | 2=ListClanDescs | 3=ListClanUsers
4=ListRoles | 5=ListEvents | 6=GetRoleOfUserInTheClan | 7=GetListPermission
8=ListUserPermissionInChannel | 9=GetNotificationClan | 10=ListMutedChannel | 11=ListStreamingChannelUsers
12=ListQuickMenuAccess | 13=GetNotificationChannel | 14=ListFriends | 15=EmojiRecentList
16=GetListEmojisByUserId | 17=ListClanBadgeCount | 18=ListChannelBadgeCount | 19=ListLogedDevice
20=ListClanUsersStatus | 21=ListChannelApps | 22=GetListFavoriteChannel | 23=ListCategoryDescs
24=ListOnboarding | 25=GetListStickersByUserId | 26=GetSystemMessageByClanId | 27=GetPinMessagesList
28=GetChannelCanvasList | 29=ListChannelTimeline | 30=ListChannelMessages | 31=ListActivity
32=ListChannelByUserId | 33=ListUserClansByUserId | 34=GetUserProfileOnClan | 35=RegistFCMDeviceToken
36=IsBanned | 37=ListThreadDescs | 38=ListArchivedChannelDescs | 39=ListChannelDetail
40=GetChannelCategoryNotiSettingsList | 41=ListRoleUsers | 42=ListChannelUsers | 43=ListChannelAttachment
44=ListChannelVoiceUsers | 45=ListUserOnline | 46=ListNotifications | 47=ListChannelUsersUC
48=ListWebhookByChannelId | 49=GetPermissionByRoleIdChannelId | 50=ListChannelSetting | 51=ListApps
52=GetApp | 53=ListForSaleItems | 54=ListClanWebhook | 55=GetUserStatus
56=ListSdTopic | 57=AddFriends | 58=AddChannelUsers | 59=RegistrationEmail
60=BlockFriends | 61=UnblockFriends | 62=UploadAttachmentFile | 63=UploadOauthFile
64=AddRolesChannelDesc | 65=CreateCategoryDesc | 66=CreateChannelDesc | 67=CreateRole
68=CreateEvent | 69=DeleteRole | 70=DeleteEvent | 71=DeleteRoleChannelDesc
72=DeleteChannelDesc | 73=CloseDMByChannelId | 74=OpenDMByChannelId | 75=DeleteAccount
76=DeleteFriends | 77=DeleteCategoryDesc | 78=DeleteNotifications | 79=DeleteClanDesc
80=UpdateUser | 81=UpdateUserProfileByClan | 82=UpdateClanOrder | 83=RemoveChannelUsers
84=LeaveThread | 85=ArchiveChannel | 86=LinkSMS | 87=ConfirmLinkMezonOTP
88=LinkEmail | 89=CreateClanDesc | 90=RemoveClanUsers | 91=BanClanUsers
92=CreateLinkInviteUser | 93=InviteUser | 94=SetRoleChannelPermission | 95=SetNotificationChannelSetting
96=SetMuteChannel | 97=SetMuteCategory | 98=SetNotificationClanSetting | 99=SetNotificationCategorySetting
100=DeleteNotificationCategorySetting | 101=DeleteNotificationChannel | 102=CreatePinMessage | 103=CreateMessage2Inbox
104=UnlinkMezon | 105=UnlinkEmail | 106=UpdateAccount | 107=UpdateUsername
108=UpdateCategory | 109=UpdateCategoryOrder | 110=UpdateRoleOrder | 111=UpdateClanDesc
112=UpdateChannelDesc | 113=UpdateChannelPrivate | 114=UpdateRole | 115=UpdateEvent
116=SearchMessage | 117=CreateClanEmoji | 118=DeleteByIdClanEmoji | 119=UpdateClanEmojiById
120=GenerateWebhook | 121=HandleWebhook | 122=UpdateWebhookById | 123=DeleteWebhookById
124=AddClanSticker | 125=UpdateClanStickerById | 126=DeleteClanStickerById | 127=ChangeChannelCategory
128=CheckDuplicateName | 129=AddApp | 130=DeleteApp | 131=UpdateApp
132=AddAppToClan | 133=CreateSystemMessage | 134=UpdateSystemMessage | 135=DeleteSystemMessage
136=StreamingServerCallback | 137=EditChannelCanvases | 138=GetChannelCanvasDetail | 139=DeleteChannelCanvas
140=AddChannelFavorite | 141=RemoveChannelFavorite | 142=CreateActiviy | 143=GetPubKeys
144=PushPubKey | 145=GetChanEncryptionMethod | 146=SetChanEncryptionMethod | 147=GetKeyServer
148=ListAuditLog | 149=GetOnboardingDetail | 150=CreateOnboarding | 151=UpdateOnboarding
152=DeleteOnboarding | 153=ListOnboardingStep | 154=UpdateOnboardingStep | 155=GenerateClanWebhook
156=UpdateClanWebhookById | 157=DeleteClanWebhookById | 158=HandleClanWebhook | 159=UpdateUserStatus
160=UpdateUserCustomStatus | 161=GetTopicDetail | 162=CreateSdTopic | 163=DeleteSdTopic
164=CreateExternalMezonMeet | 165=GenerateMeetToken | 166=RemoveParticipantMezonMeet | 167=MuteParticipantMezonMeet
168=CreateRoomChannelApps | 169=GetMezonOauthClient | 170=DeleteMezonOauthClient | 171=UpdateMezonOauthClient
172=SearchThread | 173=GenerateHashChannelApps | 174=DeleteUserEvent | 175=AddUserEvent
176=DeleteQuickMenuAccess | 177=AddQuickMenuAccess | 178=UpdateQuickMenuAccess | 179=TransferOwnership
180=SendChannelMessage | 181=UpdateChannelMessage | 182=DeleteChannelMessage | 183=ReportMessageAbuse
184=MessageButtonClick | 185=DropdownBoxSelected | 186=ActiveArchivedThread | 187=UpdateChannelTimeline
188=AddAgentToChannel | 189=DisconnectAgent | 190=CreateChannelTimeline | 191=DetailChannelTimeline
192=CreatePoll | 193=VotePoll | 194=ClosePoll | 195=GetPoll
196=ReactChannelMessage | 197=MultipartUploadAttachmentFileStart | 198=MultipartUploadAttachmentFileFinish | 199=SessionRefresh
200=SessionLogout | 201=Healthcheck | 202=UnbanClanUsers | 203=ListBannedUsers
204=GetNotificationCategory | 205=ListRolePermissions | 206=IsFollower | 207=DeletePinMessage
208=MarkAsRead | 209=UploadBatchAttachmentFile | 210=SearchCtrlK | 211=SearchMentionUsers
212=GenerateCDNSignature | 213=GetStreamPlayback | 214=LinkCDNFile | 215=SfuBreakoutRoom
216=SfuBreakoutMerge | 217=SetOverrideEveryoneChannel | 218=GetOverrideEveryoneChannel | 219=GetDMSetting
220=UpdateDMSetting | 221=RevokeAllSession | 222=RedeemProPlanCoupon | 223=ListJoinPending
224=ReviewJoinPending | 225=ReviewVoiceJoin | 226=ListUserDecorations | 227=UpdateUserDecoration
228=UpdateThreadPrivate | 229=GetQuickReactionSetting | 230=UpdateQuickReactionSetting | 231=ListClanBadges
232=UpdateClanBadges
```

## 8. Client->server operation -> Envelope field map (TS socket.ts; Py default_socket.py)
Content is always a **JSON string** inside the proto field `content` (TS `JSON.stringify` at :682-698, `stringifyMessageContent` :869). Ids are int64 on the wire, strings in TS API. Response = Envelope with echoed cid; `error` oneof => failure; `code` always 0.

| Operation | Envelope field (number) | Payload fields (proto) | Response field consumed |
|---|---|---|---|
| join clan | `clan_join` (3) | clan_id, is_last_field (true only for DM clan "0") | `clan_join` (TS returns it); Py ignores payload |
| join channel | `channel_join` (4) | clan_id, channel_id, channel_type, is_public | `channel` (2) |
| leave channel | `channel_leave` (5) | clan_id, channel_id, channel_type, is_public | (ack envelope, ignore) |
| write message | `channel_message_send` (8) | clan_id, channel_id, mode, is_public, content, mentions, attachments, references, anonymous_message, mention_everyone, avatar, code, topic_id (+id=14) | `channel_message_ack` (7) (create_time_seconds, update_time_seconds, persistent, code, username) |
| write message (alt) | ApiRequestEvent #180 `SendChannelMessage` body=ChannelMessageSend | same | raw body = ChannelMessageAck |
| update message | **ApiRequestEvent #181** `UpdateChannelMessage`, body = `ChannelMessageUpdate` (clan_id, channel_id, message_id, content, mentions, attachments, mode, is_public, hide_editted, topic_id, is_update_msg_topic, create_time_seconds) | timeout 30 s if body > 1500 B | raw body decodes as `ChannelMessageUpdate`; TS builds ack{code 1, create_time_seconds from it}; OR completed by a pushed channel_message/channel_message_ack (D5b). Legacy envelope `channel_message_update` (9) exists (TS `updateChatMessage`) but SocketManager uses 181. |
| remove message | **ApiRequestEvent #182** `DeleteChannelMessage`, body = `ChannelMessageRemove` (clan_id, channel_id, message_id, mode, is_public, has_attachment, topic_id) | | raw body decodes as ChannelMessageRemove; ack synthesised {code:2}. Legacy envelope `channel_message_remove` (10). |
| reaction | `message_reaction_event` (26, `api.MessageReaction`) | id, clan_id, channel_id, mode, is_public, message_id, emoji_id, emoji, count, message_sender_id, **action = action_delete** (true = remove) | `message_reaction_event` |
| ephemeral message | `ephemeral_message_send` (79) | receiver_ids[] (int64), message = ChannelMessageSend{clan_id, channel_id, mode, is_public, content, mentions[], attachments[], references[], anonymous_message, mention_everyone, avatar, code, topic_id, **id = message_id**} | `channel_message_ack` (fallback ack with only channel_id) |
| quick menu reply | `quick_menu_event` (84) | menu_name, message=ChannelMessageSend (content stringified), sender_id, message_sender_id | - |
| typing | `message_typing_event` (24) | clan_id, channel_id, mode, is_public (+ sender_* filled by server) | `message_typing_event` |
| last seen | `last_seen_message_event` (25) | clan_id, channel_id, mode, message_id, timestamp_seconds | same field |
| last pin | `last_pin_message_event` (34) | clan_id, channel_id, mode, is_public, message_id, timestamp_seconds, operation | same field |
| status | `status_update` (19) | status (StringValue) | - |
| custom status | `custom_status_event` (35) | clan_id, status | same field |
| voice joined | `voice_joined_event` (27) | id, clan_id, clan_name, participant, voice_channel_id, voice_channel_label, last_screenshot | same field |
| voice left | `voice_leaved_event` (28) | id, clan_id, voice_channel_id, voice_user_id | same field |
| send token | `token_sent_event` (59, `api.TokenSentEvent`) | receiver_id, amount (int32) (+note, extra_attribute, transaction_id) | same field |
| check clan name | `clan_name_existed_event` (TS) -> proto `check_name_existed_event` (41) (**TS name differs from vendored proto; the vendored proto is truth**) | name, condition_id, exist, type, clan_id | same |
| list clan emojis | `emojis_listed_event` (TS name; **absent in vendored proto**: verify) | clan_id | same |
| list stickers | `sticker_listed_event` (TS; absent in vendored proto) | clan_id | same |
| channels by user | `channel_desc_list_event` (TS; absent in vendored proto) | {} | same |
| hashtag DM list | `hashtag_dm_list_event` (TS; absent) | user_id[], limit | same |
| notification settings | `notification_{channel,category,clan}_setting_event`, `notifi_react_message_event` (TS; absent) | channel_id / category_id / clan_id | same |
| mark as read | `mark_as_read` (82) | channel_id, category_id, clan_id | - |
| ping | `ping` (22) (TCP: 3-byte frame) | {} | `pong` (23) |
The 7 rows marked "absent in vendored proto" (emojis_listed_event, sticker_listed_event, channel_desc_list_event, hashtag_dm_list_event, notification_{channel,category,clan}_setting_event, notifi_react_message_event): TS socket.ts:1242-1280 still has the methods, but the generated `rtapi/realtime.ts` / vendored `realtime.proto` contain NO such Envelope fields (grep count 0; TS class is `[key:string]: any` so it compiles) => they are dead code in TS, and Python implements none of them (`default_socket.py:1117-1190` are `# TODO` stubs returning None; only `check_duplicate_clan_name` is real and uses `check_name_existed_event`(41)). **DECISION D10**: do NOT port these 7 as envelope calls; list them in the parity matrix as "dead upstream"; the equivalent data is available through ApiRequestEvent RPCs (e.g. GetListEmojisByUserId=16, ListChannelByUserId=32, GetNotificationChannel=13, GetNotificationClan=9 per the index table; confirm exact request/response messages when porting those RPCs). Confidence high that they are dead (zero proto support), medium on the RPC replacement mapping.

**M4 resolution (2026-12-18, `crates/mezon-sdk/src/rpc.rs`)**: emojis → `GetListEmojisByUserId` (16, empty body, `EmojiListedResponse`, filtered client-side by `clan_id`); stickers → `GetListStickersByUserId` (25, empty body, `StickerListedResponse`); channel_desc_list and hashtag_dm_list → `ListChannelByUserId` (32, empty body, `ChannelDescList`; mezon-js `transport.ts` documents it as "List HashtagDMList"); notification channel/category/clan → `GetNotificationChannel` (13, `NotificationChannel` → `NotificationUserChannel`), `GetNotificationCategory` (204, `DefaultNotificationCategory` → `NotificationUserChannel`), `GetNotificationClan` (9, `NotificationClan` → `NotificationSetting`). Request/response types come from mezon-js `packages/mezon-js/transport.ts`. **Not portable**: `GetNotificationReactMessage` is absent from `ApiNameEnum`, so it has no ApiRequestEvent index; left unimplemented until upstream adds an index (open item). `check_duplicate_clan_name` stays on envelope `check_name_existed_event` (41), which is in the proto (TS's `clan_name_existed_event` is not).

## 9. Envelope oneof (vendored proto; field numbers) - server->client events
Everything with a field number below is a oneof member of `Envelope` (cid = 1). TS dispatches an inbound envelope when cid==0 or no pending executor, by iterating `InternalEventsSocket` names and emitting if the field is set & truthy (`socket.ts:464-479`). Py emits `WhichOneof("message")` generically. **DECISION D11**: Rust emits one typed `Event` variant per oneof member (all 100+, `#[non_exhaustive]`), plus `Event::Unknown{field}` for numbers not in our proto; the "TS-dispatched" subset below is the supported/stable public set, rest behind `raw-events` feature.
TS-dispatched set (`constants/enum.ts:5-49`): voice_started_event(29), voice_ended_event(30), voice_joined_event(27), voice_leaved_event(28), channel_created_event(31), channel_deleted_event(32), channel_updated_event(33), channel_archive_event(97), clan_profile_updated_event(40), clan_updated_event(39), status_presence_event(17), stream_presence_event(21), stream_data(20), channel_message(6), message_typing_event(24), message_reaction_event(26), channel_presence_event(11), last_pin_message_event(34), custom_status_event(35), user_channel_added_event(36), add_clan_user_event(43), user_profile_updated_event(42), user_channel_removed_event(37), user_clan_removed_event(38), role_event(51), give_coffee_event(47), role_assign_event(45), token_sent_event(59), clan_event_created(44), message_button_clicked(60), streaming_joined_event(53), streaming_leaved_event(54), dropdown_box_selected(64), webrtc_signaling_fwd(62), notifications(13), quick_menu_event(84), aiagent_enabled_event(94), friend_state_updated(107), voice_join_waiting_event(108), voice_join_reviewed_event(109), user_decoration_updated_event(110), clan_badges_updated_event(111), quick_reaction_setting_event(113).
Public `Events` enum exposed to bots (enum.ts:57-150) is the subset: channel_message, message_reaction_event, user_channel_removed_event, user_clan_removed_event, user_channel_added_event, channel_created/deleted/updated/archive, role_event, give_coffee_event, role_assign_event, add_clan_user_event, token_sent_event, clan_event_created, message_button_clicked, streaming_joined/leaved, dropdown_box_selected, webrtc_signaling_fwd, voice_started/ended/joined/leaved, notifications, quick_menu_event, aiagent_enabled_event, friend_state_updated + 3 agent SSE events (session_started/ended/room_summary_done from SSE, not socket).
Post-processing for channel_message (socket.ts:90-155, adapter :88-94): content JSON-parsed (safeJSONParse), reactions/mentions/attachments/references decoded from JSON-ish strings, `code` forced to 0 when absent, `id = message.id || channel_message.message_id`.
Full Envelope field table (number name: type) :
```
1 cid: int32
2 channel: Channel
3 clan_join: ClanJoin
4 channel_join: ChannelJoin
5 channel_leave: ChannelLeave
6 channel_message: api.ChannelMessage
7 channel_message_ack: ChannelMessageAck
8 channel_message_send: ChannelMessageSend
9 channel_message_update: ChannelMessageUpdate
10 channel_message_remove: ChannelMessageRemove
11 channel_presence_event: ChannelPresenceEvent
12 error: Error
13 notifications: Notifications
14 rpc: api.Rpc
15 status: Status
16 status_follow: StatusFollow
17 status_presence_event: StatusPresenceEvent
18 status_unfollow: StatusUnfollow
19 status_update: StatusUpdate
20 stream_data: StreamData
21 stream_presence_event: StreamPresenceEvent
22 ping: Ping
23 pong: Pong
24 message_typing_event: MessageTypingEvent
25 last_seen_message_event: LastSeenMessageEvent
26 message_reaction_event: api.MessageReaction
27 voice_joined_event: VoiceJoinedEvent
28 voice_leaved_event: VoiceLeavedEvent
29 voice_started_event: VoiceStartedEvent
30 voice_ended_event: VoiceEndedEvent
31 channel_created_event: ChannelCreatedEvent
32 channel_deleted_event: ChannelDeletedEvent
33 channel_updated_event: ChannelUpdatedEvent
34 last_pin_message_event: LastPinMessageEvent
35 custom_status_event: CustomStatusEvent
36 user_channel_added_event: UserChannelAdded
37 user_channel_removed_event: UserChannelRemoved
38 user_clan_removed_event: UserClanRemoved
39 clan_updated_event: ClanUpdatedEvent
40 clan_profile_updated_event: ClanProfileUpdatedEvent
41 check_name_existed_event: CheckNameExistedEvent
42 user_profile_updated_event: UserProfileUpdatedEvent
43 add_clan_user_event: AddClanUserEvent
44 clan_event_created: api.CreateEventRequest
45 role_assign_event: RoleAssignedEvent
46 clan_deleted_event: ClanDeletedEvent
47 give_coffee_event: api.GiveCoffeeEvent
48 sticker_create_event: StickerCreateEvent
49 sticker_update_event: StickerUpdateEvent
50 sticker_delete_event: StickerDeleteEvent
51 role_event: RoleEvent
52 event_emoji: EventEmoji
53 streaming_joined_event: StreamingJoinedEvent
54 streaming_leaved_event: StreamingLeavedEvent
55 streaming_started_event: StreamingStartedEvent
56 streaming_ended_event: StreamingEndedEvent
57 permission_set_event: PermissionSetEvent
58 permission_changed_event: PermissionChangedEvent
59 token_sent_event: api.TokenSentEvent
60 message_button_clicked: MessageButtonClicked
61 unmute_event: UnmuteEvent
62 webrtc_signaling_fwd: WebrtcSignalingFwd
63 list_activity: ListActivity
64 dropdown_box_selected: DropdownBoxSelected
65 incoming_call_push: IncomingCallPush
66 sd_topic_event: SdTopicEvent
67 follow_event: FollowEvent
68 channel_app_event: ChannelAppEvent
69 user_status_event: UserStatusEvent
70 remove_friend: RemoveFriend
71 webhook_event: api.Webhook
72 noti_user_channel: api.NotificationUserChannel
73 join_channel_app_data: JoinChannelAppData
74 canvas_event: ChannelCanvas
75 unpin_message_event: UnpinMessageEvent
76 category_event: CategoryEvent
77 handle_participant_meet_state_event: HandleParticipantMeetStateEvent
78 delete_account_event: DeleteAccountEvent
79 ephemeral_message_send: EphemeralMessageSend
80 block_friend: BlockFriend
81 voice_reaction_send: VoiceReactionSend
82 mark_as_read: MarkAsRead
83 list_data_socket: ListDataSocket
84 quick_menu_event: QuickMenuDataEvent
85 un_block_friend: UnblockFriend
86 meet_participant_event: MeetParticipantEvent
87 transfer_ownership_event: TransferOwnershipEvent
88 add_friend: AddFriend
89 ban_user_event: BannedUserEvent
90 active_archived_thread: ActiveArchivedThread
91 allow_anonymous_event: AllowAnonymousEvent
92 api_request_event: ApiRequestEvent
93 clan_created_event: ClanCreatedEvent
94 aiagent_enabled_event: AIAgentEnabledEvent
95 list_channel_users_banned_event: ListChannelUsersBannedEvent
96 refresh_session_event: api.Session
97 channel_archive_event: ChannelArchiveEvent
98 topic_in_message_event: TopicInMessageEvent
99 screen_share_event: ScreenShareEvent
100 voice_interactive_event: VoiceInteractiveEvent
101 metric_message_event: MetricMessageEvent
104 streaming_watch: StreamingWatch
105 sfu_breakout_room_event: SfuBreakoutRoomEvent
106 streaming_viewer_count_event: StreamingViewerCountEvent
107 friend_state_updated: FriendStateUpdated
108 voice_join_waiting_event: VoiceJoinWaitingEvent
109 voice_join_reviewed_event: VoiceJoinReviewedEvent
110 user_decoration_updated_event: UserDecorationUpdatedEvent
111 clan_badges_updated_event: api.ClanBadgeSet
112 offline_consume_event: OfflineConsumeEvent
113 quick_reaction_setting_event: api.QuickReactionSetting
```
Gaps in numbering: 102, 103 absent in vendored proto (reserved/unused upstream; `StreamingViewerCountEvent` was moved 101->106 and `MetricMessageEvent` restored to 101 in protocol v2.0.97). Unknown fields must be ignored, never fatal (TS drops undecodable frames with a log).

## 10. Other verified constants
- Defaults: host `gw.mezon.ai`, port `443`, SSL true, timeout 7000 ms, MMN `https://dong.mezon.ai/mmn-api/`, ZK `https://dong.mezon.ai/zk-api/`, agent SSE default `https://agent-dashboard.nccsoft.vn/` (MezonClientCore.ts:49-58) - matches docs/03 except the agent URL which docs omit.
- Auth: `POST /v2/apps/authenticate/token`, Basic `client_id:api_key`, `Accept: application/x-protobuf`; **TS sends a JSON body** (`JSON.stringify(body)`, api.ts:246-248, with default Content-Type `application/proto` from buildFetchOptions utils.ts:16-18!), Py sends protobuf (`api/mezon_api.py:174-200`). Server evidently accepts both. **D12**: send protobuf body, `Content-Type: application/x-protobuf` (Py-proven), fall back to JSON on 400/415 (needs live fixture; medium confidence). Response always protobuf `api.Session` (fields incl. tcp_url=10, session_id=9, ws_url=8, id_token=7, api_url=6).
- Session refresh/validity: TS refreshes when expiring within **30 s** (`isSessionExpired(30)`, `ensureValidSession(30)`).
- Socket events after reconnect require re-joining clans/channels (server does not persist subscriptions across sockets).

## 11. Q7 relevance (tungstenite buffering / sizes)
Evidence for sizing from the reference implementations: realtime frame max **1 MiB** (TCP adapter), API response max **16 MiB**, outbound queue max **8 MiB**, message content <= 4000 chars, JWT handshake <= 3 * 0xFFFFFF bytes. **DECISION D13**: configure tungstenite `WebSocketConfig{ max_message_size: 20 MiB, max_frame_size: 16 MiB, write_buffer_size: 128 KiB, max_write_buffer_size: 8 MiB }` (values chosen from the above; confirm the field names against the pinned tungstenite release in the Q7 spike - do not trust memory), and the same caps in the TCP codec. Use `feed`+explicit `flush` batching only after the 80/s limiter; no evidence that default buffering is a problem. Confidence medium; spike still required for exact API names.

## 12. Resolved / updated open questions
| Q | Answer | Confidence |
|---|---|---|
| Q4 | ws: client-side limit 80/s (TS+Py agree; server limit unknown); HTTP: 1024 ms (TS) / 1.25 s (Py) spacing; heartbeat 15 s (TS) / 10 s (Py); send timeout 10 s; connect 30 s; HTTP 7 s | medium |
| Q5 | TS cid range 1..=65535 wrapping, no skip; Py unbounded (bug). Raw/pong cid u16; Envelope cid int32 but never > 65535 in practice. Rust: wrap + skip pending. Server does not originate cids | high (client), medium (server reuse) |
| Q9 | ws_url may be bare host[:port] or URL; TS prefers new `tcp_url`; accept all forms, port default 443 | medium |
| Q7 | caps above; spike required for API names | medium |
| NEW OQ-S1 | The 7 legacy socket-query envelope fields are absent from the proto and unimplemented in Py: treat as dead; RPC replacement mapping to be confirmed when porting | high (dead) |
| NEW OQ-S2 | WS vs TCP availability for bot sessions on prod (`gw.mezon.ai`)? Needs live test; keep both transports | medium |
| NEW OQ-S3 | Does server answer handshake errors on TCP (close only?) - TS never reads a handshake reply | low |
| NEW OQ-S4 | docs/03 line "raw frame bytes 3..7 high 16 bits HTTP-like code" -> code 0 = OK, not 200; docs/03 must also add 11-byte TCP raw header, abridged framing, tcp_url, healthy endpoint, api_index source | high |
