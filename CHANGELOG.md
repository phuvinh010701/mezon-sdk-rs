# Changelog

All notable changes are recorded here (release-plz keeps it up to date from Conventional Commits).

## 0.1.0 - first release

Rust port of the Mezon SDK (Python/TypeScript reference), built on the wire protocol:

- Authentication, session renewal, healthy-endpoint fallback.
- Realtime socket over WebSocket or the abridged TCP transport, heartbeat, jittered reconnect, rejoin of clans/channels.
- Typed events (`Event`), `Client::on_event`, typed operations (send/update/delete messages, reactions, ephemeral messages, typing, presence, voice).
- Message builder with UTF-16 mention offsets, attachments, references, interactive components.
- RPC wrappers, structures (`Clan`, `Channel`, `User`, `Message`), caches with single-flight, optional SQLite store (`sqlite-cache`).
- AI-agent SSE events, meet token, play media, polls.
- MMN token transfer (`token` feature, crate `mezon-mmn`).

### Known limitations

Observed against the live gateway with a bot account; the SDK exposes the calls, the server refuses them:

- `403 Permission denied`: `list_emojis`, `list_stickers`, `list_channels_by_user`, the three
  `notification_*_setting` queries and `list_quick_menu_access`.
- `leave_channel` is answered `400 unhandled message`.
- `create_channel` for a clan channel or thread is answered with error code 3 (DM creation works).
