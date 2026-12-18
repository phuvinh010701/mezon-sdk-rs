# Parity matrix: mezon-sdk-python 1.8.3 → mezon-sdk-rs

Legend: ⬜ todo · 🟨 in progress · ✅ done (tests + docs) · ➖ intentionally dropped/changed (explain in notes).
Rows come from the Python public surface at commit `0a92940`. Update the status in the same PR that implements the row.
Each ✅ row must cite its test file in the notes. Divergences from Python go in the notes column.

## Client lifecycle & cross-cutting
| Capability | Milestone | Status | Notes |
|---|---|---|---|
| login (auth + managers + socket connect, no zk) | M2 | ✅ | `Client::connect`; tests `tests/socket.rs`, `tests/tcp.rs` |
| auto reconnect (supervisor) | M2 | ✅ | jittered backoff, rejoin of clans/channels; `tests/socket.rs`, `tests/ops.rs::joins_are_replayed_after_a_reconnect` |
| disconnect / shutdown | M2 | ✅ | `Client::shutdown` joins all tasks; `tests/socket.rs` |
| session refresh & expiry | M1 | ✅ | single-flight renewal; `tests/authenticate.rs` |
| clans/channels/users fetch-through caches | M4 | ✅ | `mezon_sdk::cache::Cache` (bounded LRU + optional TTL, single-flight misses, `apply_event`/`spawn_event_sync` under the cache's own TaskTracker, `close()`); tests `crates/mezon-sdk/tests/structures.rs` + unit tests in `src/cache.rs`. Hand-written instead of moka (dependency weight; events received during a fetch must win over its result). Divergences: TS FIFO eviction/unbounded maps → LRU with capacity; clans are fetched via `ListClanDescs` (TS fetcher always throws); cache is cleared on `Lagged`/reconnect. |
| get_channel_from_id / get_user_from_id | M4 | ✅ | `Cache::get_channel` (`ListChannelDetail`), `Cache::get_user`; tests `crates/mezon-sdk/tests/structures.rs`. Divergence: `get_user` never creates a DM (it lists DM channels and seeds peers); `Cache::dm_user` is the explicit create-DM path. Channels need no parent Clan object (no clan lookup failure as in Python). |
| DM channel creation + user cache seeding | M4 | ✅ | `Client::create_dm_channel` (CreateChannelDesc type 3, private, then join), `User::send_dm`, DM-peer seeding in `Cache::get_user`; tests `crates/mezon-sdk/tests/rpc.rs`, `crates/mezon-sdk/tests/structures.rs`. Errors are returned (TS swallows them into null). |
| send_token + ephemeral key + address + nonce | M7 | 🟨 | Implemented in crate `mezon-mmn` (`TokenSender::send_token`, `EphemeralKeyPair`, `Address::from_user_id`, `MmnClient::current_nonce` pending+1); tests `crates/mezon-mmn/tests/{vectors,send_token,rpc,amount_prop}.rs`. Pending: wiring into `mezon_sdk::Client` (needs session `id_token`). Divergences: `ok=false` returns `Err(TxRejected)` (Python returns the response); note defaults to "Transfer funds" and extra_info follows TS (adds `ExtraAttribute`, compact JSON); amounts are `TokenAmount` (u128 base units, no float); private key hex is RFC 8410 `3005` form; sends serialised per sender. |
| get_zk_proof (lazy) | M7 | 🟨 | W15 fixed: `ZkClient::prove` + lazy cached proof in `TokenSender`, regenerated and retried once when a cached proof's tx is rejected, `invalidate()` for id_token refresh; tests `crates/mezon-mmn/tests/{rpc,send_token}.rs`. Pending: Client wiring/auto-invalidate on session refresh. |
| connect/disconnect_ai_agent_sse | M6 | ✅ | `Client::connect_ai_agent_sse` -> `Event::Agent`; `tests/agent_sse_manager.rs`, `tests/ops.rs` |
| message DB (SQLite) | M4 | ✅ | Opt-in only (W14 fixed): `mezon_sdk::store::{MessageStore, MemoryMessageStore}` always, `SqliteMessageStore` behind feature `sqlite-cache` (rusqlite 0.44 bundled, blocking pool, `PRAGMA user_version` migrations, protobuf payload column, `prune`). Created only at a user-given path (TS writes `./mezon-cache/` and edits `.gitignore`). Attach with `Cache::attach_message_store`; bounded background writer drained on `Cache::close`; `Cache::fetch_message` falls back to it. Storage errors map to `Error::Network{context:"message store"}` (no storage variant yet). Tests `crates/mezon-sdk/tests/{store,cache_messages}.rs`. |
| generic client.on(name, handler) | M3 | ✅ | `Client::on_event` (typed `Event` enum, panic-isolated); `tests/ops.rs` |
| MessageBuilder: mentions s/e indices | M3 | ✅ | UTF-16 offsets (W13 fixed); `tests/message_mention.rs` |
| attachments, message ref, ephemeral builders | M3 | ✅ | `tests/message_send.rs` |
| ButtonBuilder / InteractiveMessage / forms | M5 | ✅ | `tests/message_interactive.rs` |
| Clan / TextChannel / Message / User structures | M4 | ✅ | `mezon_sdk::structures::{Clan, Channel (ChannelKind), User, Message}`: value types taking `&Client`, no back-pointers. `Channel::send`, `Message::reply`, `User::send_dm` return the sent `Message` built from payload + ack (TS `createMessageFromAck`); `Message::update` returns the edited `Message`; `Channel::{send_ephemeral, update_ephemeral, delete_ephemeral, leave, play_media}`, `Message::reply_ephemeral` (TS `reference_message_id`). Per-channel message cache in `Cache` (`messages_per_channel`, default 200 like TS; `send`/`reply`/`update_message` (fills create time from cache)/`delete_message`/`send_dm`/`fetch_message`; `observe_message` honours CHAT_UPDATE/CHAT_REMOVE codes; history survives reconnects). DM manager parity: `Cache::load_dm_channels` (initAllDmChannels, returns peer->channel map), `Cache::dm_user`; `Cache::clan_channels` = load-once `Clan.loadChannels`. Divergences: reply refs use the message's own sender fields instead of `users.fetch` (which creates a DM in TS/PY); errors returned instead of swallowed. Tests `crates/mezon-sdk/tests/{structures,cache_messages}.rs`. |
| rate limiting (ws, http) | M2 | ✅ | sliding-window limiter on the socket writer (80/s); HTTP min spacing not needed for auth only |
| logger setup | — | ➖ | dropped: `tracing` facade only, the library never installs a subscriber |

## HTTP / RPC
| Capability | Milestone | Status | Notes |
|---|---|---|---|
| authenticate (REST, Basic) | M1 | ✅ | `tests/authenticate.rs` (Python `Basic b'..'` bug not ported) |
| list_clans_descs | M1 | ✅ | `Client::list_clans` over ApiRequestEvent #2 (no cursor in `ClanDescList`); tests `crates/mezon-sdk/tests/rpc.rs`. |
| list_channel_descs | M4 | ✅ | `Client::list_channels(ChannelQuery)` (#0; the response has no cursor, `page` is not auto-followed); tests `crates/mezon-sdk/tests/rpc.rs`. |
| create_channel_desc | M4 | ✅ | `Client::create_channel` (#66); tests `crates/mezon-sdk/tests/rpc.rs`. |
| get_channel_detail | M4 | ✅ | `Client::channel_detail` (`ListChannelDetail` #39); tests `crates/mezon-sdk/tests/rpc.rs`. |
| list_channel_voice_users | M6 | ✅ | `Client::list_channel_voice_users` (#44; limit 1..=500, optional channel+type like Python); tests `crates/mezon-sdk/tests/rpc.rs`. |
| update_role | M4 | ✅ | `Client::update_role`, `Clan::update_role` (#114); tests `crates/mezon-sdk/tests/rpc.rs`. |
| list_roles | M4 | ✅ | `Client::list_roles` follows `RoleListEventResponse.cursor` (max `rpc::MAX_PAGES` = 50 pages, stops on a repeated cursor), `list_roles_page` for manual paging (#4); tests `crates/mezon-sdk/tests/rpc.rs`. |
| add_quick_menu_access | M5 | ✅ | `Client::add_quick_menu_access` (#177; fills snowflake id, bot_id, menu_type 1; snowflake sequence from the sub-ms clock, no global counter); tests `crates/mezon-sdk/tests/rpc.rs`. |
| delete_quick_menu_access | M5 | ✅ | `Client::delete_quick_menu_access` (#176; TS passes the bot id as the menu `id` - not ported); tests `crates/mezon-sdk/tests/rpc.rs`. |
| list_quick_menu_access | M5 | ✅ | `Client::list_quick_menu_access` (#12; upstream-deprecated, may be refused for bots); tests `crates/mezon-sdk/tests/rpc.rs`. |
| play_media (stn.mezon.ai) | M6 | ✅ | `Client::play_media`; wiremock tests in `tests/agent_*`; URL configurable |

## WebSocket operations (client → server)
| Capability | Milestone | Status | Notes |
|---|---|---|---|
| join_clan_chat | M2 | ✅ | `Client::join_clan`; `tests/ops.rs` |
| join_chat | M2 | ✅ | `Client::join_channel`; `tests/ops.rs` |
| leave_chat | M2 | ✅ | `Client::leave_channel`; `tests/ops.rs` |
| write_chat_message | M3 | ✅ | `Client::send_message` (join-and-retry once); `tests/ops.rs` |
| update_chat_message | M3 | ✅ | `Client::update_message` via api index 181; `tests/ops.rs` |
| remove_chat_message | M3 | ✅ | `Client::delete_message` via api index 182; `tests/ops.rs` |
| write_message_reaction | M3 | ✅ | `Client::react`; `tests/ops.rs` |
| write_ephemeral_message | M3 | ✅ | `Client::send_ephemeral/update_ephemeral/delete_ephemeral` |
| write_message_typing | M3 | ✅ | `Client::send_typing`; `tests/ops.rs` |
| write_last_seen_message | M3 | ✅ | `Client::mark_last_seen` |
| write_last_pin_message | M3 | ✅ | `Client::set_last_pin` |
| write_custom_status | M4 | ✅ | `Client::set_custom_status` |
| update_status | M4 | ✅ | `Client::update_status`; `tests/ops.rs` |
| write_voice_joined | M6 | ✅ | `Client::send_voice_joined`; `tests/ops.rs` |
| write_voice_leaved | M6 | ✅ | `Client::send_voice_leaved` |
| check_duplicate_clan_name | M4 | ✅ | `Client::check_duplicate_clan_name` via envelope `check_name_existed_event` (41) like Python (TS's `clan_name_existed_event` is not in the proto); tests `crates/mezon-sdk/tests/rpc.rs`. |
| list_clan_emoji_by_clan_id | M4 | ✅ | Dead socket query (D10) → `Client::list_emojis(Some(clan))` = `GetListEmojisByUserId` (#16) filtered by clan; tests `crates/mezon-sdk/tests/rpc.rs`. |
| list_clan_stickers_by_clan_id | M4 | ✅ | Dead socket query (D10) → `Client::list_stickers(Some(clan))` = `GetListStickersByUserId` (#25) filtered by clan; tests `crates/mezon-sdk/tests/rpc.rs`. |
| list_channel_by_user_id | M4 | ✅ | Dead socket query (D10) → `Client::list_channels_by_user` (`ListChannelByUserId` #32); tests `crates/mezon-sdk/tests/rpc.rs`. |
| hashtag_dm_list | M4 | ✅ | Dead socket query (D10); same data as `Client::list_channels_by_user` (mezon-js labels `ListChannelByUserId` "List HashtagDMList"); no separate method. Tests `crates/mezon-sdk/tests/rpc.rs`. |
| get_notification_channel_setting | M4 | ✅ | `Client::notification_channel_setting` (`GetNotificationChannel` #13); tests `crates/mezon-sdk/tests/rpc.rs`. |
| get_notification_category_setting | M4 | ✅ | `Client::notification_category_setting` (`GetNotificationCategory` #204); tests `crates/mezon-sdk/tests/rpc.rs`. |
| get_notification_clan_setting | M4 | ✅ | `Client::notification_clan_setting` (`GetNotificationClan` #9); tests `crates/mezon-sdk/tests/rpc.rs`. |
| get_notification_react_message | M4 | ➖ | Dead socket query (D10) and `GetNotificationReactMessage` has no `ApiNameEnum` index, so it cannot be sent as an ApiRequestEvent; not implemented (Python never implemented it either). See docs/research/socket.md D10 note. |

## Server events (`client.on_*` in Python → `Event` variants)
| Event | Milestone | Status | Notes |
|---|---|---|---|
| channel_message | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| channel_created | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| channel_updated | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| channel_deleted | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| token_send | M7 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| message_reaction | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| channel_user_removed | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| user_clan_removed | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| user_channel_added | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| give_coffee | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| role_event | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| clan_event_created | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| message_button_clicked | M5 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| streaming_joined_event | M6 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| streaming_leaved_event | M6 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| dropdown_box_selected | M5 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| webrtc_signaling_fwd | M6 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| voice_started_event | M6 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| voice_ended_event | M6 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| voice_joined_event | M6 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| voice_leaved_event | M6 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| quick_menu_event | M5 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| ai_agent_enabled_event | M6 | ✅ | `Event::AiagentEnabledEvent` |
| ai_agent_session_started | M6 | ✅ | `Event::Agent(AgentEvent::..)` via SSE; `tests/agent_*` |
| ai_agent_session_ended | M6 | ✅ | `Event::Agent(AgentEvent::..)` via SSE; `tests/agent_*` |
| ai_agent_session_summary_done | M6 | ✅ | `Event::Agent(AgentEvent::..)` via SSE; `tests/agent_*` |
| role_assign | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| notification | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |
| add_clan_user | M3 | ✅ | typed `Event::` variant (`src/event.rs`); classification test in `event.rs` |

## Deviations from the TypeScript SDK (final)

- The authenticate response is decoded leniently (`session_wire.rs`): the live gateway sends `Session.user_id` (field 4) length-delimited, not `int64`. Wrong-typed fields are skipped and the user id falls back to the JWT `uid` claim.
- Before the first connection, `connect()` returns a non-retryable authentication failure (4xx, or an answer it cannot parse) instead of retrying; the live gateway answers 400 for a wrong api key, which maps to `Error::Auth` like 401 and 403. After a successful connect the supervisor keeps retrying.
- Refused by the live gateway to bot sessions (403): `list_emojis`, `list_stickers`, `list_channels_by_user`, the three `notification_*_setting` queries and `list_quick_menu_access` (mezon-js documents the last one). The dead socket queries they replace have no protobuf field, so there is no other route.
- `create_channel` for clan channels and threads is refused with code 3 and no message (cause unknown; DMs work). Dropdown picks were observed as `MessageButtonClicked` (`button_id` = component id, `extra_data` = value).
- `leave_channel` is answered `400 unhandled message` although the frame matches mezon-js `leaveChat`.
- The gateway ignores `channel_type` on clan queries (observed: text and voice channels for every type), so `list_channels` filters the answer itself. mezon-js does not filter.
- `send_ephemeral` chooses the message id itself and returns it in the ack. mezon-js and the Python SDK send 0, and the gateway then stores id 0 (observed live), which can never be edited or deleted.
- `listTransactionDetail` is a no-op log in TS and is not ported.
- Polls (`create_poll`, `get_poll`, `close_poll`), `stream_playback` and `cdn_signature` are ported with client-side validation that TS lacks.
- Endpoints learnt from the healthy endpoint only influence reconnects; `Client::session()` shows the login values.
- TS `closeSocket` maps to `Client::shutdown` (the supervisor otherwise reconnects by design).
- No files are written by default (TS creates `./mezon-cache` and edits `.gitignore`); SQLite is opt-in (`sqlite-cache`).
