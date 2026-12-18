# HTTP / auth research (Q3, Q8, Q9)

Sources (all read-only): Python `mezon-sdk-python` v1.8.3 (`P`), TS `mezon-js/packages/mezon-sdk` v2.8.70, HEAD c101dcc 2026-12-17 (`T` = `.../ref/mezon-js/packages/mezon-sdk/src`), Java `mezon-java-sdk`, Go `mezon-go-sdk`, `mezon-protocol`.
No live server was contacted; "evidence" = code in the references. Confidence is stated per decision.

## 0. Headline findings (change the plan)

1. **The TS SDK (current) no longer uses HTTP for RPC.** Every `/mezon.api.Mezon/<Name>` call in TS `api.ts` goes through `invokeMezonApi` (`T/api.ts:115-160`), which sends an `Envelope{ api_request_event{api_index, api_name, body} }` over the realtime transport and gets raw bytes back (`T/socket.ts:654-733`, `sendApiRequest` `:740-766`). The `bearerToken` arg is ignored (`void bearerToken;`, e.g. `api.ts:269`). Only THREE things still use HTTP in TS: authenticate, `GET /v2/healthy/endpoint`, and playMedia.
2. Python 1.8.3 still does HTTP POST `{api_url}/mezon.api.Mezon/<Name>` for 10 RPCs (`P/mezon/api/mezon_api.py:53-64`) and uses `api_request_event` over its WS only for UpdateChannelMessage/DeleteChannelMessage (`default_socket.py:57-60,471-492,687,869`). Whether the live gateway still serves the HTTP RPC routes is **unverified** (nothing in refs proves removal; nothing proves liveness).
3. TS Session now has `tcp_url` and `session_id` (proto `Session` fields 10 and 9, `mezon-protocol/api/api.proto:782-803`); the TS default realtime transport is an "abridged TCP over TLS" framing, not WebSocket (`T/transport/abridged_tcp_adapter.ts`, `SocketManager` uses only `tcp_url ?? ws_url`, `MezonClientCore.ts:~165`). Python uses `ws_url` + WebSocket. Both fields come from the same authenticate response. (Transport details belong to docs/03-protocol.md; summarised in section 7 only where they affect HTTP/URL handling.)
4. Python bugs found (do NOT port): (a) Basic header is built as `f"Basic {credentials}"` where `credentials` is `bytes` (`api/utils.py:53-54`) => literally `Basic b'...'`; (b) `play_media` passes an absolute URL as `url_path`, which `call_api` concatenates onto `base_url` (`mezon_api.py:154,709`) => malformed URL; the unit test mocks `call_api` so it never notices (`tests/unit/test_mezon_api.py:230-292`); (c) `Session.restore_ws_url` + `use_ssl or ...` always forces wss when `use_ssl=True` default (see Q9).

## 1. Authenticate (the only mandatory HTTP call)

| Item | Value | Evidence |
|---|---|---|
| Method / path | `POST /v2/apps/authenticate/token` | TS `api.ts:234`; Py `mezon_api.py:49`; Java `MezonApi.java:71` |
| Base URL | login base = `{https\|http}://{host}:{port}`, defaults host `gw.mezon.ai`, port `443`, ssl true, timeout 7000 ms | TS `MezonClientCore.ts:57-61,~97-105`; Py `client.py:74-79,158` |
| Query string | none. NB TS `buildFullUrl` always appends a trailing `?` (`api.ts:342,358`) => `.../token?`; harmless, do not copy | |
| Auth header | `Authorization: Basic base64("<user>:<pass>")`. **TS and Java: user = bot API key (the token), pass = "" ** (`SessionManager.authenticate`: `mezonAuthenticate(apiKey, "", ...)` `session_manager.ts:14`; Java `MezonClient.java:46`). Python intends user=client_id, pass=api_key (`managers/session.py:18-20`) but its encoding is broken (0.4a). Go sends `base64("Basic <key>:")` as the whole header value (`client.go:89`, also wrong). | |
| Request Content-Type | TS: **`application/proto`** (default of `buildFetchOptions`, `utils.ts:16-18`) even though the body is JSON. Python: same (`send_binary=True` => `application/proto`, `api/utils.py:45`, `mezon_api.py:183-189`). Java: `application/json` (`MezonApi.java:133`). | server evidently tolerates both |
| Request Accept | `application/x-protobuf` (TS `api.ts:248`, Py `:186`) | |
| Request body | **JSON**, not protobuf: `{"account":{"appid":"<bot_id>","token":"<api_key>"}}` (TS `session_manager.ts:14-19`; Python `ApiAuthenticateRequest`/`ApiAccountApp` serialised with `exclude_none`, `models.py:103-113`, `utils.py:96-99`). Optional `appname`, `vars{}` exist in the model but are never sent. `appid` must be a string. | |
| Response | HTTP 200, **protobuf `mezon.api.Session`** (TS decodes unconditionally: `tsproto.Session.decode`, `api.ts:251-255`; Py decodes if CT matches else falls to `resp.json()`, which then fails in `ApiSession.from_protobuf`). 204 => empty session (TS `emptyAs`). | |
| Session fields | `created`=1 bool, `token`=2 (JWT), `refresh_token`=3 (JWT), `user_id`=4 int64, `is_remember`=5, `api_url`=6, `id_token`=7, `ws_url`=8, `session_id`=9, `tcp_url`=10 | `mezon-protocol/api/api.proto:782-803` |
| Post-processing | Decode JWT payload (no signature check): `exp` -> expires_at, `vrs` -> vars; refresh JWT `exp` -> refresh_expires_at; if `user_id` absent Python falls back to JWT claim `uid` (`session.py:47-54`, TS `session.ts:79-109`; TS leaves user_id from proto). TS throws if token does not have exactly 3 dot parts. | |
| Rate limit | TS: global serial queue, min **1024 ms** between *starts* of HTTP calls (`DEFAULT_API_QUEUE_DELAY_MS`, `api.ts:38-39`, `rate-limit_manager.ts`). Python: `AsyncLimiter(1, 1.25 s)` per `MezonApi` instance (`mezon_api.py:69-70`). | |
| Timeout | total request timeout = `timeout` (7000 ms): TS AbortController (`api.ts:162-178`), Py `ClientTimeout(total)` | |
| Retry (login) | TS `login()`: `waitFor2nTimeout`, max 10 attempts, delay 5 s doubling to cap 60 s, first attempt immediate (`helper.ts:155-188`, `MezonClientCore.ts:~295`). Python: none at login; auto-reconnect loop elsewhere. | |

**DECISION A1** (confidence: high for URL/method/body, medium for header details): Rust `authenticate` = `POST {login_base}/v2/apps/authenticate/token`, headers `Authorization: Basic base64(api_key + ":")` (TS/Java form, correctly base64-encoded), `Accept: application/x-protobuf`, `Content-Type: application/proto` carrying the JSON body (exact TS/Python wire behaviour, the only proven-live form; Java's `application/json` is the alternative), held in one constant with a config escape hatch; record in the first live capture which one the gateway needs (Q1). Body = the JSON above (serde_json, no `null`s). Decode response as `prost` `Session` irrespective of response Content-Type.

### Error body shapes (authenticate and others)
- TS: any non-2xx => `Error("Request failed with status {status} {statusText}")`; **body never read** (`api.ts:185-190`). `SessionManager` wraps it as `Authenticate failed: ...`.
- Python: `resp.raise_for_status()` => `aiohttp.ClientResponseError(status, message)`; body never read (`mezon_api.py:160`).
- No reference parses a structured error body for HTTP. The go-swagger types in `mezon-go-sdk/mezon-api` declare a Nakama-style gRPC-gateway JSON error (`{code, message, details}`) but nothing consumes it for Mezon.
- Socket RPC (TS): a non-zero code in the raw frame header => promise rejects with `{code, message}` (`socket.ts:531-566,732-733`); `code` = high 16 bits of the u32 at header offset 3; payload is the (probably text/proto) error body — unspecified.
**DECISION A2** (confidence medium): Rust `HttpError { status, body_snippet }` — keep up to 1 KiB of the body as lossy UTF-8 for diagnostics, never parse/never log the Authorization header or token. Treat 401/403 on healthy-endpoint as "re-authenticate" (matches TS), other statuses as plain errors. Do not invent a JSON error schema until a live capture exists (add to Q1 capture list).

## 2. ws_url / api_url / tcp_url / scheme handling

TS (current):
- `loginBasePath = {useSSL ? "https://" : "http://"}{host}:{port}` built once from config (`MezonClientCore.ts:~108`). `useSSL` only affects this and the later api base; there is no ws scheme logic because TS uses TLS TCP always (`tls.connect`, `abridged_tcp_adapter.ts:275-280`, `rejectUnauthorized: true`).
- After authenticate: if `session.api_url` set, `new URL(api_url)` (so it **must contain a scheme**; a bare host throws), `host`, `port || (https?443:80)`, `useSSL = protocol==="https:"`, new base = `{scheme}://{host}:{port}` (`helper.ts:84-95`, `MezonClientCore.ts:~232-242`). It then builds a NEW `MezonApi` with that base (`initManager`).
- **Downgrade guard**: if login base is `https://` and `api_url` is not https => refuse ("Refusing non-HTTPS api_url after HTTPS login.", `helper.ts:97-101`; tested in `tests/unit/api-url.spec.ts`). Keep previous endpoint on refusal.
- Socket endpoint = `session.tcp_url ?? session.ws_url`, parsed by `parseTcpUrl` (`helper.ts:46-82`): accepts bare `host`, `host:port`, `scheme://host[:port]`; default port **443**; with a scheme of `http:`/`ws:` and no port => 80. Test fixture uses scheme-less `"socket.test:443"` for tcp_url (`api-url.spec.ts:14`). `updateEndpoint` rebuilds the transport when the string changes.

Python:
- `login_url = build_url("https" if use_ssl else "http", host, port)` (`client.py:158`).
- `Session.restore_ws_url`: if value starts with neither `wss://` nor `ws://`, **prefix `wss://`** (`session.py:56-61`); api_url is NOT normalised. `initialize_managers` then `parse_url_components(api_url, use_ssl)` with `urlparse` (a scheme-less api_url yields hostname None => broken, same as TS throwing) and rebuilds `MezonApi(base=scheme://host:port)` where port defaults 443/80 (`client.py:235-258`, `api/utils.py:104-128`).
- ws: `ws_url = session.ws_url.removeprefix("wss://").removeprefix("ws://")`; `use_ssl = ws_components["use_ssl"] = use_ssl_arg(default True) OR scheme in (https,wss)`; adapter builds `{scheme}://{ws_url}/ws?lang=en&status={true|false}&token={jwt}&format=protobuf` with subprotocol `protobuf`, ping_interval None (`default_socket.py:93,196`, `websocket_adapter.py:107-122`). Consequence: a server-provided explicit `ws://` is silently upgraded to `wss://` while the default `use_ssl=True` (the "adapter prefixes another scheme" in Q9). Also the JWT goes in the query string (log redaction needed).
- Test fixtures show both shapes accepted: `ws_url="socket.example.com"` => `wss://socket.example.com`, and `ws_url="ws://..."` preserved (`tests/unit/test_session.py:19-45`).

### Q9 — DECISION (confidence: medium-high; no live capture)
The server value may be scheme-less (`host[:port]`) **or** carry a scheme; both references defensively handle both, and the only fixture of a real-looking TS value is scheme-less (`socket.test:443`). `api_url` always carries a scheme in every fixture/test of both SDKs (`https://api.example.com`, `http://api.test:7350`).
Rust normalisation (one `Endpoint::parse` function, unit-tested with all shapes):
1. `api_url`: require `http(s)://`; if scheme missing, assume `https://` and warn. Default port by scheme. Reject https->http downgrade when login base is https (TS guard).
2. `ws_url`/`tcp_url`: accept `host`, `host:port`, `ws|wss|http|https|tcp|tls://host[:port][/path]`. Explicit scheme wins (`ws`/`http` => insecure, only if `allow_insecure` config or the login base was also insecure; otherwise error — no silent upgrade AND no silent downgrade). Missing scheme => secure (`wss`/TLS) iff `use_ssl` (default true). Default port 443 (80 for insecure). Strip a trailing `/ws` path if present before re-appending it.
3. Prefer `tcp_url` only if/when the abridged-TCP transport is implemented; WebSocket path uses `ws_url`. Keep both on the Session struct (`Option<String>`).
4. Add to Q1 live capture: log the raw 3 URL fields once (redact tokens) and amend this doc.

## 3. Session refresh flow

- **Neither SDK calls a refresh-token endpoint.** Nakama-style `ApiAuthenticateRefreshRequest` exists in TS interfaces (`interfaces/api.ts:76-80`) but no method uses it; `grep authenticate/refresh` finds nothing. The realtime API enum does contain `SessionRefresh=199` and `SessionLogout=200` (`constants/api_name_enum.ts`) but no SDK code invokes them.
- "Refresh" == **re-run authenticate with the same bot credentials**:
  - TS `ensureValidSession(bufferSec=30, force=false)` (`MezonClientCore.ts:~203-238`): expired iff `exp - (now + 30) < 0` (`session.ts:71-73`); single-flight via `reAuthPromise`; uses a fresh temporary `MezonApi` on the LOGIN base (not the session api_url); `reAuthenticate` updates the existing `Session` in place (token, refresh_token, api_url, ws_url, tcp_url, id_token, session_id; `session_manager.ts:29-55`); then propagates the new token to every cached `Clan.sessionToken`. Called before `playMedia` and via `ChannelManager` callback, and in `handleReconnectSocket` when `isSessionExpired(30)`.
  - Reconnect (TS `handleReconnectSocket`, `MezonClientCore.ts:~300-345`): reuse session; if expired re-auth; try `socketManager.connect`; on failure call `GET /v2/healthy/endpoint` (throttled to once per 15 s, `HEALTHY_ENDPOINT_MIN_INTERVAL_MS`), apply any new api/ws/tcp URLs, and if endpoint changed or session renewed retry connect once; status 401/403 from healthy-endpoint => forced re-auth (`:~263-285`).
  - Python: no expiry check anywhere (`Session.is_expired` exists but is never called). Reconnect = full `get_session()` + `initialize_managers()` (`client.py:1506-1507`), i.e. re-authenticate and rebuild `MezonApi`/managers.
- JWT details: payload base64url JSON; claims used: `exp` (required), `vrs` (vars), `uid` (fallback user id). Tokens validated only structurally (3 parts).

**DECISION S1** (confidence high): implement TS behaviour: `SessionManager::ensure_valid(buffer=30 s, force)` with single-flight (`tokio::sync::Mutex<Option<Shared<..>>>` or `OnceCell`-style), re-auth on the login base, in-place `ArcSwap<Session>` update, token fan-out via watch channel (no per-clan copies). Check expiry before each token-bearing HTTP call and on reconnect. Do not implement `SessionRefresh` RPC / refresh_token exchange (no evidence of semantics); store `refresh_token` + expiry anyway. Re-auth on HTTP 401/403 once (TS only does that for healthy-endpoint; extending is a safe superset).

## 4. `GET /v2/healthy/endpoint` (TS only)

`GET {login_base}/v2/healthy/endpoint`, header `Authorization: Bearer <session_id.trim() || token>` (no Accept/Content-Type), response JSON `{"api_url","ws_url","tcp_url","session_id","user_id"}` all optional strings (`T/api.ts:71-98`, `interfaces/api.ts:55-66`). Non-2xx => `{status, payload:null}` (no throw); network/timeout error => `status 0`. Same https-downgrade assertion applies to returned `api_url`. Not rate-limited by the global limiter. **DECISION H1**: implement (needed for reconnect parity; confidence medium on JSON shape since only TS shows it).

## 5. RPC endpoints (HTTP form, Python) and their socket equivalents (TS)

HTTP form (Python only; also the form the old TS used — history not available, shallow clone): `POST {api_url}{path}`, headers `Authorization: Bearer <session.token>`, `Accept: application/proto`, `Content-Type: application/proto`, body = prost-encoded request, response = prost-encoded message (no framing, no length prefix). Query: none. Python `call_api` does `raise_for_status` then `parse_response`.

| Python method | Path | Request msg (api.proto) | Response msg | Socket api_index (TS enum) |
|---|---|---|---|---|
| list_clans_descs | /mezon.api.Mezon/ListClanDescs | ListClanDescRequest{limit,state,cursor} | ClanDescList | 2 |
| list_channel_descs | .../ListChannelDescs | ListChannelDescsRequest{clan_id,channel_type,limit,state,cursor,is_mobile} | ChannelDescList | 0 |
| create_channel_desc | .../CreateChannelDesc | CreateChannelDescRequest | ChannelDescription | 66 |
| get_channel_detail | .../ListChannelDetail | ListChannelDetailRequest{channel_id} | ChannelDescription | 39 |
| list_channel_voice_users | .../ListChannelVoiceUsers | ListChannelUsersRequest | VoiceChannelUserList | 44 |
| update_role | .../UpdateRole | UpdateRoleRequest | none decoded (Py returns raw) | 114 |
| list_roles | .../ListRoles | RoleListEventRequest | RoleListEventResponse | 4 |
| add_quick_menu_access | .../AddQuickMenuAccess | QuickMenuAccess | QuickMenuAccess (TS: emptyAs {}) | 177 |
| delete_quick_menu_access | .../DeleteQuickMenuAccess | QuickMenuAccess | Python decodes as QuickMenuAccess; TS ignores body | 176 |
| list_quick_menu_access | .../ListQuickMenuAccess | ListQuickMenuAccessRequest{bot_id,channel_id,menu_type} | QuickMenuAccessList | 12 |
| (TS-only extras) | SendChannelMessage 180, UpdateChannelMessage 181, DeleteChannelMessage 182, GenerateMeetToken 165, GetStreamPlayback 213, GenerateCDNSignature 212, CreatePoll 192, ClosePoll 194, GetPoll 195 (VotePoll 193 unused) | | | |

Note quirk: `ListChannelVoiceUsers` TS request is built with `ListChannelUsersRequest`; Python passes None-able ints (`mezon_api.py:409-416`).

Socket form (TS, current): `Envelope.api_request_event = ApiRequestEvent{api_index=1 int32, api_name=2 string, body=3 bytes, region=4 int32}` (`mezon-protocol/rtapi/realtime.proto:286-291`; Python proto may lack `region`, regenerate). Envelope field 92. Response = raw frame (cid, code, payload): see `docs/03-protocol.md`; the payload for success is the prost-encoded response message possibly with **trailing zero padding** (abridged 4-byte alignment) — TS trims trailing `0x00` bytes (`trimAbridgedPadding`, `protobuf_decode.ts:96-103`) or computes the real protobuf length by scanning fields (`protobufMessageLength`, max 1 MiB, `:25-75`) before decoding; empty body => default message. GenerateMeetToken may even return plain UTF-8 token text, not proto (`api.ts:42-59`: if first byte not 0x0a/0x12 treat bytes as UTF-8 token).

Full api_index table (declaration order, 0-based; enum is auto-numbered so any insertion shifts later values — commit c101dcc "fix clan-badge api index" proves this has bitten upstream; generate it from source in CI, never hand-edit):
`type AsyncFn<T> = () => Promise<T>;

export class RateLimiter {
  private minTimeMs: number;
  private queue: Array<{
    fn: AsyncFn<any>;
    resolve: (value: any) => void;
    reject: (error: any) => void;
  }> = [];
  private running = false;
  private lastRunAt = 0;

  constructor(minTimeMs = 1000) {
    this.minTimeMs = minTimeMs;
  }

  setMinTime(minTimeMs: number): void {
    if (minTimeMs > 0) this.minTimeMs = minTimeMs;
  }

  schedule<T>(fn: AsyncFn<T>): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      this.queue.push({ fn, resolve, reject });
      void this.run();
    });
  }

  private async run(): Promise<void> {
    if (this.running) return;
    this.running = true;

    while (this.queue.length > 0) {
      const now = Date.now();
      const wait = Math.max(0, this.minTimeMs - (now - this.lastRunAt));
      if (wait > 0) await new Promise((r) => setTimeout(r, wait));

      const job = this.queue.shift()!;
      try {
        this.lastRunAt = Date.now();
        const res = await job.fn();
        job.resolve(res);
      } catch (e) {
        job.reject(e);
      }
    }

    this.running = false;
  }
}
ListChannelDescs=0 GetAccount=1 ListClanDescs=2 ListClanUsers=3 ListRoles=4 ListEvents=5 GetRoleOfUserInTheClan=6 GetListPermission=7 ListUserPermissionInChannel=8 GetNotificationClan=9 ListMutedChannel=10 ListStreamingChannelUsers=11 ListQuickMenuAccess=12 GetNotificationChannel=13 ListFriends=14 EmojiRecentList=15 GetListEmojisByUserId=16 ListClanBadgeCount=17 ListChannelBadgeCount=18 ListLogedDevice=19 ListClanUsersStatus=20 ListChannelApps=21 GetListFavoriteChannel=22 ListCategoryDescs=23 ListOnboarding=24 GetListStickersByUserId=25 GetSystemMessageByClanId=26 GetPinMessagesList=27 GetChannelCanvasList=28 ListChannelTimeline=29 ListChannelMessages=30 ListActivity=31 ListChannelByUserId=32 ListUserClansByUserId=33 GetUserProfileOnClan=34 RegistFCMDeviceToken=35 IsBanned=36 ListThreadDescs=37 ListArchivedChannelDescs=38 ListChannelDetail=39 GetChannelCategoryNotiSettingsList=40 ListRoleUsers=41 ListChannelUsers=42 ListChannelAttachment=43 ListChannelVoiceUsers=44 ListUserOnline=45 ListNotifications=46 ListChannelUsersUC=47 ListWebhookByChannelId=48 GetPermissionByRoleIdChannelId=49 ListChannelSetting=50 ListApps=51 GetApp=52 ListForSaleItems=53 ListClanWebhook=54 GetUserStatus=55 ListSdTopic=56 AddFriends=57 AddChannelUsers=58 RegistrationEmail=59 BlockFriends=60 UnblockFriends=61 UploadAttachmentFile=62 UploadOauthFile=63 AddRolesChannelDesc=64 CreateCategoryDesc=65 CreateChannelDesc=66 CreateRole=67 CreateEvent=68 DeleteRole=69 DeleteEvent=70 DeleteRoleChannelDesc=71 DeleteChannelDesc=72 CloseDMByChannelId=73 OpenDMByChannelId=74 DeleteAccount=75 DeleteFriends=76 DeleteCategoryDesc=77 DeleteNotifications=78 DeleteClanDesc=79 UpdateUser=80 UpdateUserProfileByClan=81 UpdateClanOrder=82 RemoveChannelUsers=83 LeaveThread=84 ArchiveChannel=85 LinkSMS=86 ConfirmLinkMezonOTP=87 LinkEmail=88 CreateClanDesc=89 RemoveClanUsers=90 BanClanUsers=91 CreateLinkInviteUser=92 InviteUser=93 SetRoleChannelPermission=94 SetNotificationChannelSetting=95 SetMuteChannel=96 SetMuteCategory=97 SetNotificationClanSetting=98 SetNotificationCategorySetting=99 DeleteNotificationCategorySetting=100 DeleteNotificationChannel=101 CreatePinMessage=102 CreateMessage2Inbox=103 UnlinkMezon=104 UnlinkEmail=105 UpdateAccount=106 UpdateUsername=107 UpdateCategory=108 UpdateCategoryOrder=109 UpdateRoleOrder=110 UpdateClanDesc=111 UpdateChannelDesc=112 UpdateChannelPrivate=113 UpdateRole=114 UpdateEvent=115 SearchMessage=116 CreateClanEmoji=117 DeleteByIdClanEmoji=118 UpdateClanEmojiById=119 GenerateWebhook=120 HandleWebhook=121 UpdateWebhookById=122 DeleteWebhookById=123 AddClanSticker=124 UpdateClanStickerById=125 DeleteClanStickerById=126 ChangeChannelCategory=127 CheckDuplicateName=128 AddApp=129 DeleteApp=130 UpdateApp=131 AddAppToClan=132 CreateSystemMessage=133 UpdateSystemMessage=134 DeleteSystemMessage=135 StreamingServerCallback=136 EditChannelCanvases=137 GetChannelCanvasDetail=138 DeleteChannelCanvas=139 AddChannelFavorite=140 RemoveChannelFavorite=141 CreateActiviy=142 GetPubKeys=143 PushPubKey=144 GetChanEncryptionMethod=145 SetChanEncryptionMethod=146 GetKeyServer=147 ListAuditLog=148 GetOnboardingDetail=149 CreateOnboarding=150 UpdateOnboarding=151 DeleteOnboarding=152 ListOnboardingStep=153 UpdateOnboardingStep=154 GenerateClanWebhook=155 UpdateClanWebhookById=156 DeleteClanWebhookById=157 HandleClanWebhook=158 UpdateUserStatus=159 UpdateUserCustomStatus=160 GetTopicDetail=161 CreateSdTopic=162 DeleteSdTopic=163 CreateExternalMezonMeet=164 GenerateMeetToken=165 RemoveParticipantMezonMeet=166 MuteParticipantMezonMeet=167 CreateRoomChannelApps=168 GetMezonOauthClient=169 DeleteMezonOauthClient=170 UpdateMezonOauthClient=171 SearchThread=172 GenerateHashChannelApps=173 DeleteUserEvent=174 AddUserEvent=175 DeleteQuickMenuAccess=176 AddQuickMenuAccess=177 UpdateQuickMenuAccess=178 TransferOwnership=179 SendChannelMessage=180 UpdateChannelMessage=181 DeleteChannelMessage=182 ReportMessageAbuse=183 MessageButtonClick=184 DropdownBoxSelected=185 ActiveArchivedThread=186 UpdateChannelTimeline=187 AddAgentToChannel=188 DisconnectAgent=189 CreateChannelTimeline=190 DetailChannelTimeline=191 CreatePoll=192 VotePoll=193 ClosePoll=194 GetPoll=195 ReactChannelMessage=196 MultipartUploadAttachmentFileStart=197 MultipartUploadAttachmentFileFinish=198 SessionRefresh=199 SessionLogout=200 Healthcheck=201 UnbanClanUsers=202 ListBannedUsers=203 GetNotificationCategory=204 ListRolePermissions=205 IsFollower=206 DeletePinMessage=207 MarkAsRead=208 UploadBatchAttachmentFile=209 SearchCtrlK=210 SearchMentionUsers=211 GenerateCDNSignature=212 GetStreamPlayback=213 LinkCDNFile=214 SfuBreakoutRoom=215 SfuBreakoutMerge=216 SetOverrideEveryoneChannel=217 GetOverrideEveryoneChannel=218 GetDMSetting=219 UpdateDMSetting=220 RevokeAllSession=221 RedeemProPlanCoupon=222 ListJoinPending=223 ReviewJoinPending=224 ReviewVoiceJoin=225 ListUserDecorations=226 UpdateUserDecoration=227 UpdateThreadPrivate=228 GetQuickReactionSetting=229 UpdateQuickReactionSetting=230 ListClanBadges=231 UpdateClanBadges=232`

### Q3 — DECISION (confidence: medium-high)
- Authenticate: **always protobuf `Session` on success** (TS decodes unconditionally, no JSON branch). Content-Type of the response is unreliable.
- All `/mezon.api.Mezon/*` RPCs: **protobuf**, regardless of Content-Type. Python's `parse_response` special-cases `text/plain; charset=utf-8` AND defaults a *missing* Content-Type to `text/plain; charset=utf-8`, then treats it as binary (`api/utils.py:15-21,213-223`, comment "some api that returns binary response doesn't have Content-Type"). Explanation consistent with Go `net/http` content sniffing, which labels non-text binary as `text/plain` or `application/octet-stream`. So the "JSON or text/plain" special case is NOT evidence that any endpoint answers JSON; it is the opposite: protobuf arriving mislabelled.
- Python's JSON fallback (`resp.json()`) is reached only for: playmedia, an empty/unknown proto class (`update_role` returns whatever), or a genuine JSON content-type. No evidence any RPC endpoint returns JSON. `get_channel_detail` has a defensive `model_validate(dict)` branch with no test/fixture of JSON.
- Rust rule: if the call declares a response type, decode with prost, ignoring Content-Type; on prost decode failure, return `Error::Decode { body_prefix (<=256 B), content_type }` rather than guess JSON. Only `playmedia` is JSON/text (below). Treat 204/empty body as default message. Add a one-time live capture (Q1) per endpoint to confirm; until then no JSON fallback.
- Primary RPC transport in Rust: `api_request_event` over the realtime socket (TS parity, no Bearer needed, no separate HTTP rate limit); keep the HTTP `/mezon.api.Mezon/*` path behind a feature/config flag `rpc_transport = Socket | Http` for the 10 Python RPCs, default Socket once the socket exists (until M2 lands, HTTP is the only available route for M1). Confidence medium that HTTP RPC is still served.

## 6. playmedia (Q8)

- TS: `POST https://stn.mezon.ai/api/playmedia` hard-coded absolute URL (`api.ts:976`), called from `TextChannel.playMedia` (`TextChannel.ts:286-315`): requires `meeting_code` (voice channel) else returns `{error:"Channel not voice channel."}`; calls `ensureValidSession()` first; uses **clan session token**. Headers: `Authorization: Bearer <token>`, plus `buildFetchOptions` defaults **`Accept: application/proto`, `Content-Type: application/proto`** (body is JSON anyway). Body JSON: `{"room_name": <meeting_code>, "participant_identity", "participant_name", "url", "name"}`. Goes through the global 1024 ms limiter. Response: if `Content-Type` contains `x-protobuf|protobuf|octet-stream` => TS throws "no decoder"; else `response.json()` (shape undocumented; returns `any`). Non-2xx => `Request failed with status ...`.
- Python: same URL/body but broken URL concatenation (0.4b) and nothing in `structures/` calls it; `build_headers(bearer_token)` sends `application/json` both ways (`mezon_api.py:704`).
- Go SDK uses a different streaming host `stn.mezon.vn` (ws player, `mezon-go-sdk/constants/const.go:5`, `player.go:100`) — separate legacy/vn deployment; not playmedia HTTP.
**DECISION Q8** (confidence medium): `stn.mezon.ai/api/playmedia` is "current" as of TS 2.8.70 (2026-12-17, still hard-coded); no deprecation signal. Rust: `PlayMediaRequest` serde struct, endpoint stored in `ClientConfig.playmedia_url` defaulting to `https://stn.mezon.ai/api/playmedia` (absolute URL, never concatenated with a base), `Authorization: Bearer <session token>`, `Content-Type: application/json`, `Accept: application/json` (correct types; the server demonstrably also accepts the TS `application/proto` mislabel, so if live test rejects JSON types fall back to TS values), response returned as `serde_json::Value` (text body kept if not JSON). Ensure-valid-session first. Mark the milestone M6 item "unverified against live".

## 7. Defaults / constants to copy

| Name | Value | Source |
|---|---|---|
| DEFAULT_HOST | `gw.mezon.ai` | TS `MezonClientCore.ts:53`, Py `client.py:74` |
| DEFAULT_PORT | `443` | same |
| DEFAULT_SSL | true | same |
| DEFAULT_TIMEOUT_MS | 7000 | same |
| DEFAULT_MMN_API / ZK_API | `https://dong.mezon.ai/mmn-api/`, `https://dong.mezon.ai/zk-api/` | same |
| DEFAULT_AGENT_URL (SSE, TS only) | `https://agent-dashboard.nccsoft.vn/` | TS `:58` |
| DEFAULT_EXPIRED_TIMESPAN | 5 min (Python const, unused for HTTP) | `client.py:80` |
| API queue min interval | 1024 ms (TS global) / 1 req per 1.25 s (Py per instance) | |
| Session buffer | 30 s before expiry | TS |
| healthy-endpoint throttle | 15 s | TS |
| Login retry | 10 attempts, 5 s -> x2 -> 60 s cap | TS `helper.ts:155` |
| WS (Py) heartbeat/send/connect timeouts | 10 s / 10 s / 30 s | `default_socket.py:~66`; TS: heartbeat 15 s, send 10 s, connect 30 s (`socket.ts:197-200`) |
| TCP transport limits (TS) | realtime frame <= 1 MiB, API response <= 16 MiB, write queue <= 8 MiB, cid u16 wraps 65535 -> 1 | `abridged_tcp_adapter.ts:51-54`, `socket.ts:~228` |

Raw API response frame differs by transport: WebSocket (Py) `[0xFF][cid u16 BE][code u32 BE]payload` (7-byte header, `default_socket.py:53-55,263-300`; code high 16 = status, low 16 == 0xFF => FIN, else more chunks for the same cid); TCP (TS) adds a **u32 BE payload length** => 11-byte header (`abridged_tcp_adapter.ts:110-134`). Handshake on TCP: `0xEF, len/4 (or 0x7F + 3-byte LE), token bytes zero-padded to 4` (`:75-96`). These belong in docs/03-protocol.md.

## 8. Concrete action items for the Rust port

1. `mezon-sdk::http`: `reqwest` (rustls) client, one `Authenticator` + `RpcHttp` + `PlayMedia`; shared limiter (>= 1024 ms spacing for HTTP, configurable; keep RPC-over-socket unthrottled).
2. `Endpoint::parse` per Q9 with table-driven tests (bare host, host:port, ws/wss/http/https/tcp, trailing /ws, IPv6 literal, missing scheme on api_url).
3. Goldens: JSON authenticate body; Basic header for key `abc` => `Basic YWJjOg==`; Session protobuf decode (fields 1-10); JWT exp parsing; expiry-with-buffer test; downgrade-guard test (port from `api-url.spec.ts`).
4. `api_name_enum`: generate `ApiIndex` constants from TS source (script in `scripts/`), CI diff check; do not hand-write.
5. Live capture checklist (Q1): authenticate response headers + the 3 URL fields; one RPC over HTTP (does `/mezon.api.Mezon/ListClanDescs` still answer? content-type?); `/v2/healthy/endpoint`; playmedia request/response; error body for 401/500; which Content-Type authenticate requires.
