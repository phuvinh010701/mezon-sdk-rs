# Q6 + message construction + structures API (TS vs Python)

Sources (read-only). TS = /private/tmp/claude-501/s/763450346690/scratchpad/ref/mezon-js/packages/mezon-sdk/src (abbrev TS:). PY = /Users/nguyenphuvinh/Documents/personal/mezon-sdk-python/mezon (abbrev PY:). PROTO = ref/mezon-protocol. FE = official web client, github.com/mezonai/mezon (main), fetched raw, cited by path.

## 0. Headline decisions (read this first)

| # | Question | DECISION | Confidence |
|---|---|---|---|
| Q6 | Unit of mention/hashtag/emoji/markdown s/e | **UTF-16 code units**, s inclusive, e exclusive (text.substring(s,e) == token), counted over the t string. NOT scalars, NOT bytes, NOT graphemes. | High (~85%). Evidence is indirect: neither SDK computes offsets; the official FE does, in JS (see 1.1). One live fixture (emoji-prefixed mention) takes it to ~99%. |
| Q6b | Who computes offsets in the SDKs? | Nobody. TS and PY both take caller-supplied s/e. The Rust SDK must expose a helper converting byte ranges / str::find matches to UTF-16 offsets. | High |
| H1 | Hashtag JSON key | channelId (camelCase). PY alias channelid is a mismatch/bug. Deserialize both (serde alias), serialize channelId. | High (FE IHashtag{channelId}, TS Hashtag.channelId) |
| H2 | Emoji JSON key | emojiid (all lowercase) | High (FE, TS, PY agree) |
| H3 | IDs inside content JSON (channelId, emojiid) | JSON strings (FE/TS use strings). PY models them as int -> JSON numbers (bug; unsafe above 2^53). | High |
| E1 | Content bytes | proto content field is a string holding compact JSON of ChannelMessageContent, unset fields omitted, UTF-8, non-ASCII NOT escaped (serde_json default). | High for TS parity; PY differs (3.2) |
| E2 | Size limit | Reject client-side if serialized_json.encode_utf16().count() > 4000 (TS parity); config knob. PY has no check. | Medium (server limit unverified) |

## 1. Q6 - offsets

### 1.1 Evidence
- TS SDK has NO offset algorithm. Mentions are passthrough: TS:interfaces/client.ts:307-334 (s?: number // start position, e?: number // end position); TS:mezon-client/structures/TextChannel.ts:84-111 forwards mentions untouched. Searched all of ref/ (TS, Java, Go, light-sdk): no codePointAt/indexOf-based mention code anywhere.
- PY test helper (the only "algorithm" in either SDK) /Users/nguyenphuvinh/Documents/personal/mezon-sdk-python/tests/helpers.py:6-30: s = text.index(at_name); e = s + len(at_name) - Unicode scalars, docstring claims "matching the JS SDK" (false for astral chars; JS .length is UTF-16). tests/test_mentions.py:36-107 use e=len(name)+1; the one emoji case ("@here 🧪 ...") has the emoji AFTER the mention so the bug never triggers.
- Authoritative source: official web client mezonai/mezon libs/utils/src/lib/utils/processEntitiesDirectly.ts: const s = offset; const e = offset + length; const display = content.substring(offset, offset + length); -> JS string indices = UTF-16 code units, e exclusive. Entities are Telegram-style (tt fork), whose offsets are UTF-16 by definition. Mapping: MentionName -> {user_id|role_id, s, e, display}; Hashtag -> hg:{s,e,channelId}; CustomEmoji -> ej:{s,e,emojiid}; Bold -> mk:{s,e,type:'b'}, Code -> 'c', Pre -> 'pre' (+language), Url -> getLinkType(url).
- Wire: proto MessageMention.s/e are int32 (PROTO/api/api.proto:196-213: id=1,user_id=2,username=3,role_id=4,rolename=5,create_time_seconds=6,s=7,e=8). Server stores them; clients slice with JS substring, so only UTF-16 renders correctly in web UI.
- Caveat: no SDK test pins this. Add fixture F-Q6-1 (example 2) and confirm live that "😀 @Bob" with s=3,e=7 highlights "@Bob".

### 1.2 Rust algorithm (DECISION)
~~~
fn utf16_range(text: &str, byte_start: usize, byte_end: usize) -> (u32, u32) {
    let s = text[..byte_start].encode_utf16().count();
    let e = s + text[byte_start..byte_end].encode_utf16().count();
    (s as u32, e as u32)   // i32 on the wire; error if > i32::MAX
}
~~~
- Public API: MentionBuilder::user(user_id, username).at(text, "@Alice") finds the first occurrence at/after a cursor (so repeated names work) and returns Err when the token is absent (PY ValueError parity); plus Mention::from_byte_range.
- Do not use grapheme clusters (ZWJ family emoji counts 8 UTF-16 units, example 3).
- Property test: for any text and any char-boundary range, utf16_slice(text,s,e) == &text[range]; compare against a Node substring oracle fixture.
- Mention e includes the leading @ (e = s + len("@name")), so slice == "@name".

Offsets computed from the JS algorithm:
| text | token | UTF-16 (s,e) | scalar (PY) | UTF-8 bytes |
|---|---|---|---|---|
| @Alice hi | @Alice | 0,6 | 0,6 | 0,6 |
| 😀 @Bob hi | @Bob | **3,7** | 2,6 | 5,9 |
| Hi 👨‍👩‍👧 @An and @Bình! (ZWJ family) | @An | **12,15** | 9,12 | 22,25 |
| same | @Bình | **20,25** | 17,22 | 30,36 |
| é café @Zoë (e + U+0301) | @Zoë | 8,12 | 8,12 | 10,15 |
| 🇻🇳🇻🇳 #general ok (4 regional indicators) | #general | **9,17** | 5,13 | 17,25 |

## 2. ChannelMessageContent schema (JSON inside the content string)

TS TS:interfaces/client.ts:527-537; PY PY:models.py:672-688; FE superset mezonai/mezon libs/utils/src/lib/types/index.ts (~l.440-470).

| JSON key | Type | Meaning | TS | PY |
|---|---|---|---|---|
| t | string | message text | yes | text alias t |
| contentThread | string | thread/topic title text | yes | yes |
| hg | [{s,e,channelId}] | hashtag (#channel) | yes | alias bug channelid |
| ej | [{s,e,emojiid}] | custom emoji | yes | yes |
| lk | [{s,e}] | link ranges | yes | yes |
| mk | [{s,e,type}] | markdown ranges | yes | yes (enum subset) |
| vk | [{s,e}] | voice-room link | yes | yes |
| embed | [InteractiveMessageProps] | embed/form cards | yes | yes |
| components | [{components:[{id,type,component}]}] | action rows | IMessageActionRow[] or any | typed MessageActionRow |

Markdown type strings: SDK (TS client.ts:591-600, PY models.py:460-472): t (triple backtick), s (single), pre, c (code), b (bold), lk, vk, lk_yt. FE EBacktickType (types/messageLine.ts) adds i, st, u, sp, lk_fb, lk_tt, lk_ogp. FE-only content keys seen: e2ee, pre, bm, canvas, cvtt, callLog, tp, cid, fwd, lky, isCard, is_qr, rpl, lsnt, question, answers (poll/canvas etc).
DECISION: typed struct for the 9 SDK fields; MarkdownType = newtype-string enum so unknown values round-trip; #[serde(flatten)] extra: serde_json::Map on content so unknown FE keys round-trip on receive/update/ref re-serialisation. All fields skip_serializing_if = "Option::is_none". Confidence high.

Related wire structs (Rust must populate ALL proto fields, unlike PY):
- MessageMention (api.proto:196-213): JSON analogue {user_id|role_id, username|rolename, s, e}. PY _add_mentions (message_builder.py:51-74) DROPS rolename (bug). TS passes the whole object to ts-proto.
- MessageAttachment (api.proto:278-295: filename, size i32, url, filetype, width, height, thumbnail, duration). PY drops thumbnail/duration (message_builder.py:77-101). TS type lacks them (client.ts:273-296) - extend.
- MessageRef (api.proto:298-319: message_id, message_ref_id, content, has_attachment, ref_type, message_sender_id, _username, _avatar, _clan_nick, _display_name). PY _add_references (message_builder.py:104-124) sends only ref_id, sender_id, username, content, has_attachment. TS Message.reply (Message.ts:113-122) sends ref_id, sender_id, username, avatar, content.
- Proto ids are int64. TS uses decimal strings; PY ints. Rust: u64/i64 newtype ids, string in JSON, varint on wire.

## 3. Exact encoding

### 3.1 TS path (reference)
1. SocketManager.writeChatMessage (TS:mezon-client/manager/socket_manager.ts:314-347): JSON.stringify(content ?? {}).length > 4000 -> throw "message.content exceeds the allowed length! ... Maximum total of 4000 characters"; then socket.writeChatMessage(clan_id, channel_id, mode, is_public, content, mentions ?? [], attachments ?? [], references ?? [], anonymous_message, mention_everyone, avatar, code, topic_id); on error code===3 or message containing "Must join channel before sending messages" -> socket.joinChat(clan_id, channel_id, channel_type ?? typeFromMode(mode), is_public) then retry ONCE (socket_manager.ts:276-312, 340-346). typeFromMode: DM(4)->3, GROUP(3)->2, THREAD(6)->7, CHANNEL(2)/default->1.
2. socket.ts:1077-1110 builds Envelope {channel_message_send:{clan_id, channel_id, mode, is_public, content, mentions, attachments, references, anonymous_message, mention_everyone, avatar, code, topic_id}}; send() (socket.ts:682-698) does channel_message_send.content = JSON.stringify(content) (same for channel_message_update, ephemeral_message_send.message.content, quick_menu_event.message.content), assigns cid (generatecid 1..65535 wrap, socket.ts:229-239), encodes Envelope. Ack = response.channel_message_ack.
3. JSON.stringify: compact (no spaces), undefined omitted, key order = insertion order, non-ASCII raw, lone surrogates escaped.
4. Alternate (unused by the SDK classes) sendChannelMessage (socket.ts:876-915) encodes ChannelMessageSend as proto and posts via /mezon.api.Mezon/SendChannelMessage with stringifyMessageContent (string passes through, else JSON.stringify(content ?? {})). Note the Envelope path would double-encode a pre-stringified string; the Rust API takes typed content only.
5. Update: socket_manager.ts:386-409 (same 4000 check; no join-retry); socket.ts:917-977 uses api_request_event{api_index, api_name:"UpdateChannelMessage", body: ChannelMessageUpdate bytes}, timeout 30 s if body > 1500 bytes else 10 s; ack decode ackFromUpdateResponse (:292-336). ChannelMessageUpdate (realtime.proto:573-598): clan_id, channel_id, message_id, content, mentions, attachments, mode, is_public, hide_editted, topic_id, is_update_msg_topic, create_time_seconds (u32 original create time; TS Message.update fills from cache, Message.ts:145-176). Delete = api_request_event DeleteChannelMessage with ChannelMessageRemove{clan_id,channel_id,message_id,mode,is_public,has_attachment,topic_id} (socket.ts:979-1016, realtime.proto:601-620); local ack synthesised {code:2, persistence:false}. Reaction = Envelope message_reaction_event{id,clan_id,channel_id,mode,is_public,message_id,emoji_id,emoji,count,message_sender_id,action:action_delete} (socket.ts:1112-1141).
6. Rate limiting: every send goes through AsyncThrottleQueue(80/s) (TS:mezon-client/utils/AsyncThrottleQueue.ts:1-47; 10 ms poll loop; FIFO start). Shared per client (MezonClientCore.ts:88). PY has no queue on sends.

### 3.2 PY path (differences NOT to port)
- ChannelMessageBuilder._prepare_content (message_builder.py:36-49): json.dumps(dict) or json.dumps(content.model_dump(by_alias=True)). Python json.dumps defaults: separators ", " and ": " (spaces) and ensure_ascii=True (emoji become surrogate-pair escapes); pydantic model_dump without exclude_none emits every unset field as null. Expected PY output for ChannelMessageContent(t="😀 ok") (derived from code; NOT executed, offline env): {"t": "\ud83d\ude00 ok", "contentThread": null, "hg": null, "ej": null, "lk": null, "mk": null, "vk": null, "embed": null, "components": null}. Server tolerates it, but Rust must emit the compact TS form.
- PY ephemeral wraps ChannelMessageBuilder in EphemeralMessageSend{message, receiver_ids}, sets message.id = message_id (message_builder.py:222-269), and reads the ack from Envelope field channel_message (default_socket.py:803-808), whereas TS reads channel_message_ack with fallback (socket.ts:1062-1070). DECISION: accept either.
- _set_optional_fields uses truthiness for avatar/topic_id (0 skipped) - equivalent under proto3 default-skip.

### 3.3 Rust wire summary (DECISION)
Envelope channel_message_send -> ChannelMessageSend{clan_id, channel_id, content(JSON string), mentions[], attachments[], references[], mode, anonymous_message, mention_everyone, avatar, is_public, code, topic_id, id} (field numbers 1..14, realtime.proto:541-570). serde_json::to_string (compact). 4000-unit check on the JSON string. Keep join-and-retry-once on "Must join channel"/code 3. Keep a send queue (80/s, configurable; Q4 open).

## 4. Concrete input -> output examples (compact JSON as JSON.stringify / serde_json emit)
1. Plain: t="hello" -> {"t":"hello"}.
2. Emoji before single mention (F-Q6-1): text "😀 @Bob hi", mention user 42 "Bob" -> content {"t":"😀 @Bob hi"}, mentions [{user_id:42, username:"Bob", s:3, e:7}] (PY would send s=2,e=6 - wrong highlight).
3. Multi-mention with ZWJ family emoji (F-Q6-2): text "Hi 👨‍👩‍👧 @An and @Bình!" -> mentions [{user_id:1,username:"An",s:12,e:15},{user_id:2,username:"Bình",s:20,e:25}] (family emoji = 8 units; scalars would give 9..12 / 17..22).
4. Flags + hashtag (F-Q6-3): "🇻🇳🇻🇳 #general ok" with channel 1779484504377790464 -> {"t":"🇻🇳🇻🇳 #general ok","hg":[{"channelId":"1779484504377790464","s":9,"e":17}]}.
5. Mixed hashtag/emoji/markdown: text "#general :smile: **x**" -> {"t":"#general :smile: **x**","hg":[{"channelId":"1779484504377790464","s":0,"e":8}],"ej":[{"emojiid":"1783455465049239552","s":9,"e":16}],"mk":[{"type":"b","s":17,"e":22}]} (markdown range semantics for the ** markers vs rendered text are UNVERIFIED; FE builds INewPosMarkdown positions after stripping markers - confirm live).
6. Buttons (TS ButtonBuilder.ts:6-16; PY button_builder.py:37-76): add_button("btn1","Click Me",PRIMARY).add_button("btn2","Danger",DANGER), rows [{components: built}] -> {"t":"Pick","components":[{"components":[{"id":"btn1","type":1,"component":{"label":"Click Me","style":1}},{"id":"btn2","type":1,"component":{"label":"Danger","style":4}}]}]} (key order id,type,component; PY adds "url" and "disable":true when set - TS lacks them; adopt PY superset).
7. Mention everyone: t="@here hello", mention_everyone=true -> content {"t":"@here hello"} and ChannelMessageSend.mention_everyone=true (field 9); no mentions entry (both SDKs; PY test_mentions.py:58-69).
8. Reply: msg.reply({t:"ok"}) -> references [{message_ref_id:<orig id>, message_sender_id:<orig sender>, message_sender_username: clan_nick||display_name||username, message_sender_avatar: clan_avatar||avatar, content: JSON.stringify(orig.content)}] (Message.ts:113-122), topic_id = orig.topic_id || "0" (:137). Ref content is the ORIGINAL content serialised as a nested JSON string, e.g. "{\"t\":\"hi\"}". PY Message.reply uses json.dumps(self.content) if dict else str(self.content) (message.py:115-117; pydantic str(model) is not JSON - bug).
9. Protobuf golden (hand-encoded, proto3 default-skip): ChannelMessageSend{clan_id=1779484504377790001, channel_id=1779484504377790002, content={"t":"@Alice hi"}, mentions=[{user_id=1779484504377790464, username="Alice", e=6}] (s=0 omitted), mode=2, is_public=true} = 08b19c80b6a8f7ffd81810b29c80b6a8f7ffd8181a117b2274223a2240416c696365206869227d22131080a080b6a8f7ffd8181a05416c696365400638025801 ; mention submessage = 1080a080b6a8f7ffd8181a05416c6963654006. Re-verify with prost in the first test.
10. Embed InteractiveBuilder("T").setDescription("D").addField("N","V",true) -> {"embed":[{"color":"#3498DB","title":"T","fields":[{"name":"N","value":"V","inline":true}],"timestamp":"2026-12-18T02:00:00.000Z","footer":{"text":"Powered by Mezon","icon_url":"https://cdn.mezon.vn/1837043892743049216/1840654271217930240/1827994776956309500/857_0246x0w.webp"},"description":"D"}]} (colour random from palette; key order = construction order; tests must inject colour/clock).

## 5. Interactive messages

### 5.1 Embed (IInteractiveMessageProps TS client.ts:414-436; builder TS:structures/InteractiveMessage.ts:11-158; PY structures/interactive_message.py:35-402)
Fields: color, title, url, author{name,icon_url,url}, description, thumbnail{url}, fields[{name,value,inline,options,inputs,max_options}], image{url,width,height}, timestamp, footer{text,icon_url}.
Builder defaults (both): random colour, fields:[], timestamp now, footer {text:"Powered by Mezon", icon_url:"https://cdn.mezon.vn/1837043892743049216/1840654271217930240/1827994776956309500/857_0246x0w.webp"}. Differences: TS timestamp toISOString() (ms, Z); PY datetime.utcnow().isoformat() (microseconds, no Z, deprecated API). TS colour = random of 18 (helper.ts:1-24: #1ABC9C #11806A #57F287 #1F8B4C #3498DB #206694 #9B59B6 #71368A #E91E63 #AD1457 #F1C40F #C27C0E #E67E22 #A84300 #ED4245 #992D22 #BCC0C0 #FFFF00); PY random 24-bit. DECISION: TS palette, RFC3339 ms Z timestamp, injectable clock/rng; methods = union of TS+PY (setColor/setTitle/setUrl/setFooter exist only in PY; setAuthor/Thumbnail/Image/Description both). Omit None keys (PY emits nulls, e.g. valueSelected:null, placeholder:null).
Enums: EMessageComponentType BUTTON=1 SELECT=2 INPUT=3 DATEPICKER=4 RADIO=5 ANIMATION=6 GRID=7; EButtonMessageStyle PRIMARY=1 SECONDARY=2 SUCCESS=3 DANGER=4 LINK=5; EMessageSelectType TEXT=1 USER=2 ROLE=3 CHANNEL=4 (TS client.ts:467-490).
Field builders:
- text: {name,value,inline}.
- input: {name,value:desc||"",inputs:{id,type:3,component:{id:"<id>-component",placeholder,defaultValue:opt.defaultValue??"",type:opt.type??"text",textarea:opt.textarea??false}}} (TS:57-80).
- select: inputs:{id,type:2,component:{options:[{label,value}],valueSelected}} (TS:82-102).
- radio: inputs:{id,type:5,component:[{label,value,name?,description?,style?,disabled?}],max_options?} (max_options sits in inputs, not on the field; TS:104-122).
- datepicker: inputs:{id,type:4,component:{}}; animation: inputs:{id,type:6,component:{url_image,url_position,pool[],repeat?,duration?}}.
FE-only component props (input placeholder/required/style; select option description/default; button icon PLAY|PAUSE; GRID): keep #[serde(flatten)] extra on component props.

### 5.2 Components / buttons
Rows: components:[{components:[{id:String,type:u8,component:{label,style,url?,disable?}}]}]. Button-click events arrive as MessageButtonClicked (TS MezonClient.ts:139-142) - events doc.

## 6. Ephemeral messages
TS TextChannel.sendEphemeral (TextChannel.ts:195-226): receiver_id string|string[] -> receiver_ids[]; base = clan_id, channel_id, channel_type, mode=modeOf(channel_type), is_public=!is_private (:184-193); mentions ?? [], attachments ?? []; code = TypeMessage.Ephemeral (12); topic_id = (topic_id_from_ref ?? topic_id) || "0"; avatar = users.get(clientId)?.avartar ?? ""; references built from reference_message_id via messages.fetch + users.fetch(sender) (:162-182, content=JSON.stringify(ref.content)). updateEphemeral (:228-259): code 14 (UpdateEphemeralMsg), message_id -> proto ChannelMessageSend.id (field 14). deleteEphemeral (:261-284): code 15, content {"t":"deleteEphemeral"}, empty mentions/attachments/references. Envelope ephemeral_message_send{message:ChannelMessageSend, receiver_ids} (realtime.proto:508-511). Same 4000 check and join-retry as normal send. PY has only send (text_channel.py:132-194), no update/delete; its reference path crashes (self.clan.users.fetch: Clan has no users) and uses str(message_ref.content) (python repr, not JSON). DECISION: port TS semantics fully (send/update/delete, multi receivers) with typed Content (TS content:any is too loose).
TypeMessage (TS constants/enum.ts:196-216 == PY enum.py:190-211): Chat0 ChatUpdate1 ChatRemove2 Typing3 Indicator4 Welcome5 CreateThread6 CreatePin7 MessageBuzz8 Topic9 AuditLog10 SendToken11 Ephemeral12 UpcomingEvent13 UpdateEphemeralMsg14 DeleteEphemeralMsg15 Contact16 Location17 Poll18.
Mode mapping (TS src/utils/helper.ts:16-31): DM(3)->4, GROUP(2)->3, CHANNEL(1)/APP(8)/MEZON_VOICE(10)->2, THREAD(7)->6, else 0. PY (helper.py:15-35) omits APP and MEZON_VOICE (-> 0, bug). ChannelType: CHANNEL1 GROUP2 DM3 GMEET_VOICE4 FORUM5 STREAMING6 THREAD7 APP8 ANNOUNCEMENT9 MEZON_VOICE10; StreamMode: CHANNEL2 GROUP3 DM4 CLAN5 THREAD6 (TS enum.ts:175-194).

## 7. Structures API surface

### 7.1 Client-level caches (TS MezonClientCore.ts:90-93, 657-864; PY client.py:164, 638-705, 812-903)
- clans: CacheManager<id,Clan>, channels: CacheManager<id,TextChannel>, users: CacheManager<id,User>; unbounded; fetch(id) = cache hit else fetcher + set. Fetchers: clans always throws "Can not find clan" (TS:657-659); channels: listChannelDetail(token,id) (reject if channel_id empty or "0"), build TextChannel under clans.get(channel.clan_id ?? "0") (TS:661-678; the clan may be undefined - latent bug; PY creates the Clan on miss via _get_clan_desc, client.py:638-688); users: CREATES A DM channel with that user and returns a bare User{id, dmChannelId} (TS:680-700; PY:690-704) - "fetch user" has a side effect and returns no profile data.
- Synthetic DM clan: clan id "0" is unshifted into the clan list (socket_manager.ts:173-178), created as Clan{id:"0",name:"unknown"}, skipped when loading channels (:220-222) and joined with socket.joinClanChat("0", true) AFTER DM channels are cached (:212-214).
- Startup DM seed: ChannelManager.initAllDmChannels -> listChannelDescs(token, type=DM(3)); keep descs with channel_id, user_ids[0] and type==3; map user_ids[0] -> channel_id (channel_manager.ts:22-65; PY channel.py:28-58); each desc becomes a TextChannel in clan "0" (_cacheDmChannel, TS:709-731) and a bare User per DM peer.
- On every incoming ChannelMessage (TS MezonClient.ts:214-217 -> MezonClientCore.ts:743-846): (1) persist to sqlite, (2) if clan_id != "0" clan.loadChannels() (PY compares int to "0" -> always true, client.py:826 bug), (3) channels.fetch, (4) put Message into channel.messages, (5) upsert User from sender fields (username, clan_nick, clan_avatar, avatar, display_name, dm channel from map). TS updates existing profile fields on each message; PY only creates once (client.py:887) -> stale profiles. Port TS behaviour.
- Other internal listeners (TS MezonClient.ts:50-62, 214-319): ChannelCreated/Updated -> replace the TextChannel object (loses message cache; PY _update_cache_channel similar) - improve: update in place (TS has updateFromDesc at TextChannel.ts:74-82, unused here); thread updated with status==1 -> joinChat; ChannelDeleted -> delete from both caches; UserClanRemoved -> drop users; AddClanUser (self -> joinClanChat + build Clan + loadChannels; other -> upsert User); UserChannelAdded (self) -> joinChat(public=!channel_private); TokenSend (sender==self) -> DM the receiver "Funds Transferred: <n.toLocaleString()>₫ | <note||'Transfer funds'>" with code SendToken(11) (:309-319).

### 7.2 CacheManager (TS utils/CacheManager.ts:3-57; PY managers/cache.py:182-358)
API: size, get, set, fetch, first, filter, map, values, delete (+PY keys/items/clear). Eviction when size >= maxSize: TS evicts the FIRST inserted (FIFO) even when overwriting an existing key; PY true LRU (move_to_end on get/set), no evict on overwrite, and single-flight dedupe of concurrent fetch (TS has none). Only TextChannel.messages is bounded: 200 (TextChannel.ts:55-71; PY text_channel.py:79-81). DECISION: Rust AsyncCache<K,V> = LRU + single-flight fetch + optional max (maintained crate or ~80 lines over lru/moka; run research-crate skill); values as Arc<V>; fetcher errors not cached.

### 7.3 Clan (TS structures/Clan.ts:22-182; PY clan.py:35-165)
Fields: id, name, welcome_channel_id, clan_name, channels cache (fetcher delegates to client.channels), sessionToken, apiClient, clientId. Methods: updateFromDesc(desc, token) (TS), getClient(), loadChannels() (once; dedupes in-flight load via _loadingPromise; PY lacks dedupe) / reloadChannels() -> listChannelDescs(token, CHANNEL(1), clan_id), filter empty objects, build TextChannel into clan cache AND client cache (Clan.ts:107-132); listChannelVoiceUsers(limit=500) (0<limit<=500; TS Clan.ts:134-164 only clan; PY has channel_id/channel_type(default GMEET_VOICE)/state/cursor), updateRole(roleId, body), listRoles(limit,state,cursor). TS refreshes the token via client.ensureValidSession() before each call (Clan.ts:99-105); PY uses the stored session_token (goes stale). DECISION: Rust Clan holds a handle to the session manager (not a copied token) and refreshes on demand.

### 7.4 TextChannel (TS TextChannel.ts:20-317; PY text_channel.py:45-198)
Fields: id, name, channel_type, is_private (!!channel_private), category_id ("0" default), category_name, parent_id ("0"), meeting_code, clan, messages cache. Methods: send(content, mentions?, attachments?, mention_everyone?, anonymous_message?, topic_id?, code?) -> enqueue, build ReplyMessageData{clan_id, channel_id, channel_type, mode, is_public=!is_private, ...}, write, then createMessageFromAck (TS returns a full Message cached under ack.message_id with sender_id = bot id, create/update time from ack seconds, code/username/persistence from ack, TextChannel.ts:113-160; PY returns the raw ack - port TS, it enables .update()/.react() chaining); sendEphemeral/updateEphemeral/deleteEphemeral (section 6); playMedia(url, participantIdentity, participantName, name) (voice only: needs meeting_code, sends room_name,participant_identity,participant_name,url,name via apiClient.playMedia; returns {error:"Channel not voice channel."} / {error:"Token not found."} instead of throwing - port as Result; endpoint check = Q8). messages fetcher reads sqlite by (id, channel_id, clan_id) and throws "Message X not found on channel Y!" (TS:55-71; PY ignores clan_id, text_channel.py:86-90).

### 7.5 Message (TS Message.ts:40-230; PY message.py:40-231)
Fields: id (alias message_id), clan_id, channel_id, sender_id, content, mentions, attachments, reactions, references, topic_id, create_time_seconds, update_time_seconds, code(0), username(""), create_time, update_time, persistent, persistence(false), mode(0), channel. Methods: reply(content, mentions?, attachments?, mention_everyone?, anonymous_message?, topic_id="0", code?) (fetches the sender via users.fetch - which may create a DM as a side effect - to fill the reference; improve: use sender fields already on the incoming message, then cache, never create a DM); update(content, mentions?, attachments?) (refreshes create_time_seconds from cache, topic_id||"0", is_update_msg_topic = !!topic_id, then updates local content/mentions/attachments and re-caches; PY returns only the ack); react({id?, emoji_id, emoji, count, action_delete?}) (id/emoji_id default "0"); delete(). All mutating calls run through the shared throttle queue (TS).

### 7.6 User (TS User.ts:31-105; PY user.py:36-106)
Fields: id, username, clan_nick, clan_avatar, display_name, avartar (sic; PY avatar), dmChannelId. Methods: private createDmChannel and sendDM(content, code?, attachments?): lazily create DM -> dmChannelId + cacheDmChannel; send ReplyMessageData{clan_id:"0", channel_id:dm, channel_type:3, mode:4, is_public:false, content, attachments, code} (no mentions/references); TS then returns a Message via the cached channel; PY returns the ack and never caches the channel. Error "Can not get dmChannelId for this user <id>!".
DM creation (ChannelManager.createDMchannel TS channel_manager.ts:75-110; PY channel.py:69-98): require /^\d+$/ user id (PY: no check) -> createChannelDesc(token, {clan_id:"0",channel_id:"0",category_id:"0",type:3 (DM),user_ids:[userId],channel_private:1}) using ensureValidSession() token (HTTP) -> socket.joinChat(desc.clan_id, desc.channel_id, desc.type, false) -> return desc. TS swallows every error into null; DECISION: Rust returns Result<DmChannel, Error> with typed errors (invalid id / api / join).

### 7.7 Sqlite message cache (TS sqlite/MessageDatabase.ts:6-111; PY messages/db.py:30-200)
TS: better-sqlite3, ./mezon-cache/mezon-messages-cache.db, table messages_v2(id, channel_id, clan_id, sender_id, content, mentions, attachments, reactions, msg_references, topic_id, create_time_seconds; PK(id,channel_id,clan_id)) + index on channel_id; JSON columns; INSERT OR REPLACE; side effect: appends the cache dir to the cwd .gitignore (TS:19-40) - do NOT port. PY: aiosqlite, table messages PK(id,channel_id), WAL + synchronous=NORMAL. DECISION: persistence behind a MessageStore trait with a bounded in-memory default and an optional sqlite feature (rusqlite/sqlx via research-crate); key (clan_id, channel_id, id); no filesystem writes unless configured. Mentions persisted as JSON keep UTF-16 s/e.

### 7.8 Send queue / ordering
One AsyncThrottleQueue (80 tasks/s sliding 1 s window; tasks start FIFO but are not serialised, so results can complete out of order). Rust: tokio-based limiter shared per client; preserve FIFO start order.

## 8. Python defects to fix in the port (checklist)
1. Offsets in scalars (tests/helpers.py) -> UTF-16.
2. hg key channelid + numeric id (models.py:437) -> channelId string.
3. json.dumps with null fields + ASCII escaping + spaces (message_builder.py:36-49) -> compact, omit None.
4. Encode drops rolename, thumbnail, duration, avatar/clan_nick/display_name/ref_type (message_builder.py:51-124).
5. No 4000 check, no join-and-retry, no throttle on send.
6. send returns the raw ack, not Message; no ephemeral update/delete.
7. Ephemeral refs crash (clan.users) and use str(content) (non-JSON); Message.reply ref content str(self.content) when not dict.
8. convert_channeltype_to_channel_mode misses APP/MEZON_VOICE.
9. clan_id != "0" int/str comparison (client.py:826); user profile never refreshed (client.py:887); token copied into Clan.
10. Embed: naive utcnow().isoformat(); null-filled components.
11. TS defects also not to copy: format_message_input.ts:12-18 returns the key NAME on JSON.parse failure (content="content"); typo field avartar; DB writes .gitignore; clans fetcher always throws; CacheManager.set evicts on overwrite; users.fetch creates DMs.

## 9. Fixtures to create (for the port-module skill)
- fixtures/content/*.json: golden compact JSON for examples 1-6 and 10 (fixed colour/time).
- fixtures/offsets.json: table in 1.2 (generate with a 20-line Node script using indexOf; commit script + output).
- fixtures/wire/channel_message_send_mention.hex = example 9, round-trip decode with mezon-protocol.
- Live check F-Q6-1/2 (staging bot): send examples 2 and 3 in a real channel, confirm highlight; record in docs/08 as Q6 resolved.
