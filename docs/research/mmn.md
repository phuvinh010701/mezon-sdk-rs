# Q2 — MMN / ZK token-transfer flow (research result)

Sources (read-only): `ref/mmn-sdk/mmn-client-js/src/{mmn-client,zk-client,types}.ts`, `ref/mmn-sdk/go-sdk/client/{crypto,types,convert,client,client_test}.go`, `ref/mmn-sdk/go-sdk/proto/{tx,account}.proto`, `ref/mmn-sdk/donet-sdk/MmnDotNetSdk.Tests/*`, PyPI `mmn-sdk==1.0.1` wheel (unpacked in `scratchpad/pypi/whl/mmn/`), `mezon-sdk-python/mezon/client.py:482-567`, `mezon-js/packages/mezon-sdk/src/mezon-client/client/MezonClientCore.ts:471-570`. Live read-only probes of dong.mezon.ai were done (2026-12-18).

## 0. Headline decisions

| # | Decision | Conf. |
|---|----------|-------|
| D1 | Q2 answer: the Go/TS/Python references are complete and mutually consistent for the wire format. **No FlatBuffers, no protobuf on this path.** The signed payload is a plain UTF-8 pipe-joined string; transport is JSON-RPC 2.0 over HTTPS POST. No `proto.fbs` exists in mmn-sdk. Do NOT add the `flatbuffers` crate. | 97% |
| D2 | Rust SDK uses the JSON-RPC HTTP path (what Python/TS mezon SDKs use). The gRPC `go-sdk` path (tonic) is out of scope. | 95% |
| D3 | Test vectors: no upstream golden signature vectors exist (Go tests are live-network integration tests). Two upstream-pinned vectors exist (address, pubkey) and I generated a full deterministic signature vector (section 9) with an independent implementation (python `cryptography`, Ed25519 is deterministic). Q2 "test network": none public; mainnet read-only RPC works unauthenticated (section 8). | 90% |
| D4 | Crates: `ed25519-dalek 3.0.0`, `bs58 0.5.1`, `sha2 0.11.3`, `base64 0.23.1`, `serde_json 1.0.157`, `getrandom 0.4.4` (for the seed), `zeroize 1.9.2`. Amounts as `u128`/decimal strings, no bignum crate. | 90% |

## 1. Endpoints and defaults

- Defaults (Python `client.py:82-83`, TS `MezonClientCore.ts:55-56`): MMN `https://dong.mezon.ai/mmn-api/`, ZK `https://dong.mezon.ai/zk-api/`. Request timeout = client timeout (default 30000 ms in mmn libs; mezon client passes its own `timeout_ms`).
- MMN: single URL, `POST` JSON-RPC 2.0 to the base URL itself (TS `mmn-client.ts:197` posts to `baseUrl` verbatim; Python `mmn_client.py:63,103` does `rstrip("/")`). **Live-verified both with and without trailing slash work** (HTTP 200). DECISION: `trim_end_matches('/')`, POST there.
- ZK: `POST {endpoint}/prove`. TS builds `${endpoint}/${path}` => double slash `.../zk-api//prove` (bug-ish; server tolerates it, live: both return same response). Python strips the slash. DECISION: strip trailing `/`, post to `{endpoint}/prove`.
- Headers: `Content-Type: application/json`, `Accept: application/json` (+ user extras). No auth header on either service (ZK auth is the `jwt` in the body).
- Dong client (red envelope QR, `dong-client.ts`) and Indexer client are NOT part of the Python `send_token` flow; skip (optionally later: `POST {dong}/api/v1/red-envelopes/qr/claim-amount?id=..`, `.../qr/{id}/claim`).

## 2. JSON-RPC (MMN)

Request (TS `mmn-client.ts:172-178`, Py `:92-97`): `{"jsonrpc":"2.0","method":M,"params":P,"id":N}`; `id` is a per-client incrementing integer starting at 1 (use `AtomicU64`). Python sends `params` = `{}` when none.
Response: `{"jsonrpc":"2.0","id":N,"result":{...}}` or `{"jsonrpc":"2.0","id":N,"error":{"code":i,"message":s,"data":any}}`. HTTP status is 200 even for RPC errors (live: unknown method => HTTP 200 + `{"code":-32601,"message":"method not found","data":"nope"}`). Non-2xx => treat as HTTP error (`HTTP {status}: {reason}`). RPC error message format used upstream: `JSON-RPC Error {code}: {message}`.

Methods used (lower-case, dotted):
1. `account.getcurrentnonce` params `{"address": <b58 addr>, "tag": "latest"|"pending"}` => `{"address","nonce":u64,"tag","error":""}`. Live example: `"nonce":94548902,"tag":"pending","error":""`. Treat non-empty `error` as failure (Go proto `account.proto:36-41` has the field).
2. `account.getaccount` params `{"address"}` => `{"address","balance":"<decimal string>","nonce":u64,"decimals":u32}` (live: `decimals: 6`).
3. `tx.addtx` params `{"tx_msg":{...TxMsg...},"signature":"<b58>"}` => `{"ok":bool,"tx_hash":str,"error":str}` (TS `:598`, Py `:356-362`). `error` may itself be a JSON string like `{"message":"..."}`; TS `MezonClientCore.ts:560-567` parses it and throws `Transaction failed: <message||raw>` when `ok==false`. Python `send_token` returns the response without raising; DECISION: Rust `send_token` returns `Err(TxRejected{message})` when `ok==false` (TS behaviour; safer).
(gRPC-only extras in go-sdk, not needed: GetTxByHash, SubscribeTransactionStatus, Health.)

## 3. TxMsg JSON (what goes in `tx_msg`)

Field order/types (TS `types.ts:50-61`, Py `types.py:76-88`, proto `tx.proto:28-39`):
```
type: i32 (0=TRANSFER_BY_ZK, 1=TRANSFER_BY_KEY, 2=USER_CONTENT)
sender: string (b58 address)      recipient: string (b58 address)
amount: string (decimal, scaled)  timestamp: u64 (ms since epoch)
text_data: string                 nonce: u64
extra_info: string (JSON text, or "")
zk_proof: string (b64 from ZK service, "" for type 1)
zk_pub: string (b64, "" for type 1)
```
- `amount` is a JSON **string**; `nonce`/`timestamp`/`type` JSON numbers. All 10 keys always present (Python `model_dump()`, TS object literal).
- `timestamp` default = now in **milliseconds** (TS `Date.now()`, Py `int(time.time()*1000)`); **not part of the signature** (Go tests use seconds; server evidently tolerant). Use ms.
- Type 1 (TRANSFER_BY_KEY, faucet/admin) and type 2 (USER_CONTENT) exist; Python send_token only uses type 0. DECISION: implement type 0 fully in M7; types 1/2 are cheap (same serializer) - expose `TxType` enum, implement type 1 `send_transaction_by_private_key` optionally.

## 4. Signing bytes (exact)

Serializer (Go `crypto.go:17-21`, TS `mmn-client.ts:589-592`, Py `:240-244`) — identical in all three:
```
msg = "{type}|{sender}|{recipient}|{amount}|{text_data}|{nonce}|{extra_info}"   // UTF-8 bytes, no trailing newline/NUL
```
- 6 pipes, integers in plain base-10 (no padding), `amount` the decimal string. **timestamp, zk_proof, zk_pub are NOT signed.** No escaping of `|` in text_data (`text_data` / `extra_info` containing `|` just flow in; server reads the same way). Empty `extra_info` => trailing `|` with nothing after it.
- Signature = **Ed25519 pure (RFC 8032, no prehash/context)** over those bytes with the ephemeral key (64 bytes).
- `signature` field encoding:
  - type 1: `base58(sig64)`.
  - type 0 and 2 (all others): `UserSig` JSON then base58 of that JSON's UTF-8 bytes: `{"PubKey":"<std-base64 padded of pub32>","Sig":"<std-base64 padded of sig64>"}`. Key names are exactly `PubKey`, `Sig` (Go struct has no json tags, `types.go:UserSig`, `[]byte` => base64 std padded). TS uses compact `JSON.stringify`; Python `json.dumps` default (with spaces after `:` and `,`); Go compact. Server parses JSON, so any works; DECISION compact (build the string by hand or `serde_json` with struct field order PubKey, Sig).
- Go `Verify` (`crypto.go:55-97`) documents server-side check: type 1 => pubkey = b58-decode(**sender**); else parse UserSig, require pub len 32 / sig len 64, verify with embedded pubkey. (ZK verification, linking the ephemeral pub to the address, is by the server via `zk_proof`/`zk_pub`, see `go-sdk/zkverify/verify.go`: Groth16 over BN254, args sender, pubKey, proofB64, pubB64.)

## 5. Address derivation, key formats

- **Address from user id** (Py `:209-228`, TS `:455-460`, Go `GenerateAddress`): `base58(SHA-256(utf8(user_id_decimal_string)))` — 32 bytes, Bitcoin base58 alphabet, **no checksum, no multibase, no version byte**. user_id is the Mezon numeric id as decimal string (Python coerces int->str). Pinned vector (.NET `MmnClientTests.cs:121-127`): `"3767478432163172990"` => `DqrAfFo3yDQJhKuUo948RG4XfygHJPEe4UhcXxHF8hS2` (reproduced).
- **Address validation** (TS `validateAddress`, Py `validate_address`, Go `ValidateAddress`): base58-decodes OK and length == 32. (Go additionally checks curve-point only for USER_CONTENT donation-campaign-feed.) Also reject sender == recipient (TS `:485`, Py `:326`). In Python/TS `send_token` the sender/recipient are *user ids* hashed via `get_address_from_user_id`; `send_transaction_by_address` skips hashing.
- **Ephemeral keypair** (Py `:183-207`, TS `:392-453`): 32 random bytes seed (CSPRNG) => Ed25519 key. `public_key` = `base58(pub32)` (this string is sent to ZK service as `ephemeral_pk`; address-style, not hashed). `private_key` = **hex of a PKCS#8-ish DER** blob = 48 bytes: `30 2e 02 01 00 30 0b 06 03 2b 65 70 04 22 04 20 || seed32`. NOTE upstream bug: AlgorithmIdentifier length byte is `0x0b` instead of RFC 8410's `0x05` (Go/.NET fixtures: `302e020100300506032b657004220420<seed>`). Signing code ignores everything except the **last 32 bytes** (`private_key_bytes[-32:]`, TS `:544`), so the blob never leaves the client and is not validated by anyone. DECISION: Rust `EphemeralKeyPair` keeps a `SigningKey` internally (zeroize on drop, Debug redacted), exposes `public_key: String` (b58) and `private_key_hex()` emitting the **RFC 8410-correct** `3005` form (matches Go/.NET fixtures and `SigningKey::to_pkcs8_der`); accept either form on import by taking the last 32 bytes. Document the deviation in docs/parity (cosmetic; wire unaffected).
- Key generation in Rust: `getrandom::fill(&mut [u8;32])` then `SigningKey::from_bytes(&seed)` (avoids the rand 0.10/rand_core 0.10 trait churn; `getrandom 0.4.4` fn is `pub fn fill(dest:&mut [u8]) -> Result<(),Error>`, verified on docs.rs). The TS LCG/Math.random fallback must NOT be ported.
- Pinned key vectors (Go `client_test.go`): seed `f6d1c48c25d3705715959eb1a750cafe8ce1a95ef9738a4d634b24f206dad506` => pub b58 `2Bq5iv3hxDf7Z8moNVmLzKKKFBWoV48BZ1M1ppqqRJ5j` (reproduced); faucet seed `8e92cf392cef0388e9855e3375c608b5eb0a71f074827c3d8368fac7d73c30ee` => pub b58 `tCpERuK8HdBMFVShya49pgfBFVyxbzzgDp7EKKE2Nx6` (computed). Test addresses `8BH3ZXoAptWYbAc69221kKDrrPzvc4RaJ248qdbTs6k5`, `CanBzWYv7Rf21DYZR5oDoon7NJmhLQ32eUvmyDGkeyK7` (valid 32-byte b58).

## 6. ZK client

Request (TS `zk-client.ts:79-100`, Py `zk_client.py:85-130`): `POST {zk}/prove`, JSON body, key order irrelevant:
```json
{"user_id":"<client_id decimal string>","ephemeral_pk":"<b58 ephemeral pub>","jwt":"<session.id_token>","address":"<b58 address from user id>","client_type":"mezon"}
```
- `client_type`: `"mezon"` (default, always used by the SDKs) or `"oauth"`.
- `jwt` = the session's **`id_token`** (Py `client.py:496`, TS passes `id_token` at `MezonClientCore.ts:513-519`); it is NOT the auth token/refresh token. Needs a session carrying `id_token` (check Session model in the protocol crate has it).
- Response: `{"data":{"proof":"<b64 string>","public_input":"<b64 string>"}}`. Return `data`. Pass `proof` => `zk_proof`, `public_input` => `zk_pub` verbatim (opaque base64 strings; Go test shows both are padded std-base64; do not decode/re-encode). Sample proof/pub pair is in `client_test.go` (TestClient_SendToken) for deserialisation tests only.
- Errors: live probe with bogus jwt => HTTP **400**, plain-text body `authentication failed` (not JSON). Map non-2xx to `ZkError{status, body_text}`.
- Proof is bound to the ephemeral key + address, so it must be (re)fetched whenever the ephemeral key is regenerated. Python does keygen + proof once in `login()` (`client.py:440-442`) and never refreshes; TS memoises with an init-promise (`mmnInitialized`). The proof may expire along with the id_token. DECISION: generate key + proof lazily on first `send_token` (single-flight via `tokio::sync::OnceCell`/mutex), invalidate on `id_token` refresh or on a ZK-related `tx.addtx` rejection, retry once. (Server-side proof TTL unknown - open item O1.)

## 7. send_token algorithm (end to end)

Input: `receiver_id` (user id), `amount` (u64 whole tokens), optional `sender_id` (default client id), `sender_name`, `note`, `extra_attribute`, `mmn_extra_info` map (Python model `models.py:393-403`; TS `BaseSentTokenRequest`). `timestamp` on the request is ignored by both SDKs.
1. `sender_addr = addr(sender_id)`, `recipient_addr = addr(receiver_id)`; ensure `sender_addr != recipient_addr` and both valid.
2. `n = account.getcurrentnonce {address: addr(client_id), tag:"pending"}`.nonce. **Note: nonce is read for `this.clientId`, not `sender_id`.** `tx.nonce = n + 1` (both Python `client.py:549` and TS `:550`). Never use `latest` for sending.
3. `amount_scaled = amount * 10^6` decimal string (see 7a).
4. `extra_info` JSON (7b). `text_data = note`; TS default `"Transfer funds"` when note falsy (`:551`); Python passes `note` raw (None => ""). DECISION: TS default `"Transfer funds"`.
5. Build TxMsg type 0, `timestamp = now_ms`, `zk_proof/zk_pub` from ZK; sign (section 4); `tx.addtx`.
6. On `ok=false` => error (section 2). Return `{ok, tx_hash}`.
Concurrency note: nonce fetch + submit is racy for concurrent sends; DECISION: serialise `send_token` per client with an async `Mutex` (no local nonce cache; `pending` tag already counts mempool txs).

7a. Amount scaling: constant `DECIMALS = 6` (TS `mmn-client.ts:155`, Py `:28`, Go `NATIVE_DECIMAL = 6`). `scaled = amount * 10^6` (TS BigInt, Py int, no overflow). The account RPC also returns `decimals` (live 6) - optionally use it for display only. Rust: `u64 * 1_000_000` in `u128` => `to_string()`; reject 0 amount for type 0/1 (Go `ErrInvalidAmount` for non-USER_CONTENT). Amount arrives as integer only (Python/TS signature takes int/number); fractional tokens not supported by the SDK APIs. Python's `parse_amount` (`float*10^6`) in utils is lossy and unused; do not port.
7b. extra_info JSON (the exact string is signed and sent, so key order is only cosmetic):
- Python (`client.py:545-551` + `types.py ExtraInfo.to_dict`): `{"type": "transfer_token", "UserSenderId": "<sender>", "UserSenderUsername": "", "UserReceiverId": "<receiver>"}` — all values strings (`str(v)`), None omitted, `json.dumps` default separators (`", "`/`": "`).
- TS (`MezonClientCore.ts:535-543`), richer: insertion order `ExtraAttribute` (default ""), `UserSenderUsername` (sender_name or ""), `type`:"transfer_token", then any `mmn_extra_info` entries (override earlier same-named keys in place), then `UserSenderId`, `UserReceiverId` (always win). Compact `JSON.stringify`. ETransferType values: `give_coffee`, `transfer_token`, `unlock_item` (go-sdk adds legacy constants `token-transfer`, `give-coffee`, `dong-give-coffee`, `donation-campaign`, `withdraw-campaign`, `lucky-money`, `donation-campaign-feed`).
- DECISION: follow TS (superset of Python: Python's output is the same set when sender_name/extra_attribute/mmn_extra_info are absent, minus `ExtraAttribute`). Use `serde_json` with `preserve_order` (IndexMap) or build with a `Vec<(String,Value)>`; compact separators; values are strings (ids as decimal strings, `ExtraInfo` type is `string | string[]` in TS so `Value` for custom keys). Without `extra_info` (None) the field is `""`.

## 8. Live read-only probes (2026-12-18, UA `mezon-sdk-rs-research/0.1`)
- `POST https://dong.mezon.ai/mmn-api/` `account.getaccount` for `DqrAf...hS2` => 200 `{"jsonrpc":"2.0","id":1,"result":{"address":"DqrAf...","balance":"0","nonce":0,"decimals":6}}`.
- `account.getcurrentnonce` (pending) at `.../mmn-api` (no slash) => 200 `{"result":{"address":...,"nonce":94548902,"tag":"pending","error":""}}` (nonce value for an address that had balance 0 / nonce 0 in getaccount: pending nonce appears to be a global/odd counter or the two methods differ; do not assume `pending >= account.nonce` semantics; just use `pending + 1` like upstream. Open item O2).
- Unknown method => 200, error -32601 `method not found`.
- ZK `/prove` bad auth => 400 `authentication failed` (text/plain), identical with `//prove`.
=> A live-gated (`#[ignore]` / env var) read-only integration test for nonce/account is feasible without credentials; sending needs a real Mezon `id_token` + funded user.

## 9. Test vectors for fixtures (generated; reproduce with `scratchpad/research/vec.py`)
Independent implementation (python `cryptography` Ed25519 + hand-rolled base58 + hashlib), seed `f6d1c48c25d3705715959eb1a750cafe8ce1a95ef9738a4d634b24f206dad506`, pub b58 `2Bq5iv3hxDf7Z8moNVmLzKKKFBWoV48BZ1M1ppqqRJ5j`, pub b64 `EaHcYTAo8yav68O/qsxJMoNCv3yhIH2JnP/rgmOMcHY=`.
- Address vectors: `sha256("3767478432163172990")` => `DqrAfFo3yDQJhKuUo948RG4XfygHJPEe4UhcXxHF8hS2` (upstream); user `1840000000000000001` => `26HygD6JrNGpAjKGLrb5x6nhFdctrgXgDzEk1HZcNCSw`; user `1840000000000000002` => `HDooZNoHcV2mzBgpbSeDPFaUy7bSHkZRvgT7rsCgs8yA`.
- Type 0 tx: type 0, amount `5000000`, text_data `Transfer funds`, nonce 7, extra_info (compact):
  `{"ExtraAttribute":"","UserSenderUsername":"","type":"transfer_token","UserSenderId":"1840000000000000001","UserReceiverId":"1840000000000000002"}`
  signing string = `0|26HygD6JrNGpAjKGLrb5x6nhFdctrgXgDzEk1HZcNCSw|HDooZNoHcV2mzBgpbSeDPFaUy7bSHkZRvgT7rsCgs8yA|5000000|Transfer funds|7|<extra_info above>`
  Ed25519 sig (hex) = `aa38a73c8f4ab486372af185e42d67e02b4e0db54a462dbeec095c5a4eb377d85c6a7b4b41b63f2baba336137a97ea5e4a6519a68c0494885fce4afaac256108`
  UserSig JSON = `{"PubKey":"EaHcYTAo8yav68O/qsxJMoNCv3yhIH2JnP/rgmOMcHY=","Sig":"qjinPI9KtIY3KvGF5C1n4CtODbVKRi2+7AlcWk6zd9hcantLQbY/K6ujNhN6l+peSmUZpowElIhfzkr6rCVhCA=="}`
  `signature` (b58 of UserSig JSON) = `2hmtNf4MMkiMiyrBhfDoab5SYyiHcLBekAwSVyCLpmHK6sfXLgY1P1rt1V23kaixdWbfkWh99PY7pPeqiuA4QVooKqnhsy2ebam7zytk9wQfUzg4RrNmaFqaYXBjNwiw68pMQ5H2QZ3bgfedaNBHHer4nXkXWLauLbVPRucyxPCkiayt2vDd7FBCuVmnnBySBQydRDsj5tvu2pEPcjn`
- Type 1 (same fields but type 1 and signing string starting `1|`): `signature` = `2vFX5uSjyGxgUavpSPmBuWnahYeJHfEubBrh6xfwQ9pMmFVgbQfLnkW6YDWXZm3KKUD8PSGWU5jULisKBoWoqbZ1` (b58 of raw sig).
Caveat: these are self-generated (not server-validated); Ed25519 determinism + three upstream implementations sharing the format make them trustworthy.

## 10. Rust crates (crates.io API, queried 2026-12-18 with descriptive UA)

| crate | version | MSRV | use / decision |
|---|---|---|---|
| ed25519-dalek | **3.0.0** (2026-07-06; rc since 06-18) | 1.85 | Yes. Deps: curve25519-dalek ^5, ed25519 ^3, sha2 ^0.11, subtle, optional zeroize (default feature), rand_core ^0.10 (optional, feature `rand_core`). Use `default-features=true` (fast, zeroize); no `rand_core`/`pkcs8` features needed. API verified on docs.rs 3.0.0: `SigningKey::from_bytes(&SecretKey)`, `verifying_key()`, `to_bytes()`, `try_sign` via `Signer` trait, `to_pkcs8_der` (needs `pkcs8` feature, optional). `SigningKey::generate<R: CryptoRng>` exists but needs `rand_core` feature + rand 0.10 - skip; use getrandom. |
| bs58 | **0.5.1** (2024-03-19, still latest, 240M dl) | - | Yes: `bs58::encode(bytes).into_string()`, `bs58::decode(s).into_vec()`. Bitcoin alphabet by default. Mature, no newer release. |
| sha2 | **0.11.3** (2026-11-30; 0.11.2 yanked) | 1.88 | Yes (`Sha256::digest`). Already pulled by dalek. MSRV 1.88 <= repo 1.90 OK. |
| base64 | **0.23.1** (2026-08-04) | 1.71 | Yes: `base64::engine::general_purpose::STANDARD` (padded) for UserSig. Note new major 0.23 since 0.22.1; check the Engine API at compile time. |
| serde_json | 1.0.157 | 1.71 | Yes (enable `preserve_order` for extra_info ordering). |
| getrandom | **0.4.4** | 1.85 | Yes, for the 32-byte seed: `getrandom::fill`. |
| zeroize | 1.9.2 | 1.85 | Optional explicit use for the seed buffer. |
| reqwest | 0.13.5 | 1.85 | HTTP for MMN/ZK (check against docs/04-tech-stack.md choice; `json` + rustls features). |
| flatbuffers | 26.12.11 | - | **Not needed** (no FlatBuffers anywhere in mmn-sdk). Skip. |
| num-bigint | 0.5.1 | - | Not needed: u64*10^6 fits u128; if balance parsing needed use `u128`/`String`. (Go uses uint256 for balances; a balance string can theoretically exceed u128 - keep balance as `String` or add `ruint` later only if arithmetic needed.) |
| ring, ed25519-compact | 0.17.14 / 2.6.1 | - | Rejected: dalek 3 is stable, ubiquitous, constant-time, pure Rust. |
| pkcs8 | 0.11.0 | 1.85 | Only via dalek `pkcs8` feature if `private_key_hex` PKCS#8 export wanted; hand-writing the fixed 16-byte prefix + seed is simpler (no dep) - DECISION: hand-write. |
Cargo.toml in repo currently has none of these (workspace deps list only bytes/prost/thiserror...) => add via research-crate protocol in M7 (`mezon-mmn` crate or feature `mmn`).

## 11. Rust design implications (M7)
- Types: `MmnClient{http, base_url, next_id: AtomicU64}`, `ZkClient`, `EphemeralKeyPair`, `TxMsg`, `SignedTx{tx_msg, signature}`, `ExtraInfo` (ordered map of string/array values), `AddTxResponse`, `NonceResponse`, `AccountResponse`, `ZkProof{proof, public_input}`. `TxMsg` serialises with `amount: String`, others as above.
- Pure functions to unit-test with section 9 vectors: `address_from_user_id`, `serialize_for_signing`, `sign_tx`, `scale_amount`, `build_extra_info`.
- Errors: `HttpStatus`, `JsonRpc{code,message,data}`, `InvalidAddress`, `SameSenderRecipient`, `TxRejected(String)`, `Zk{status,body}`, `Timeout`.
- Wiremock/httpmock tests for the three RPC methods and `/prove` using the shapes above.

## 12. Open items (residual risk)
- O1: ZK proof lifetime / refresh semantics unknown (no doc); mitigated by invalidate-and-retry-once.
- O2: `pending` nonce semantics vs `account.nonce` (live sample odd); follow upstream `pending+1`.
- O3: No successful `tx.addtx` captured (needs funded account + valid id_token): signature acceptance is verified only by 3-implementation agreement + Go `Verify`. Recommend one manual live smoke before release.
- O4: Server tolerance for ms vs s `timestamp` (not signed; TS/Py use ms, Go tests use s).
- O5: Python `sender_id` int coercion (leading zeros lost) - use strings in Rust.

## M7 implemented (2026-12-18)

Crate `crates/mezon-mmn` (deps added: ed25519-dalek 3.0.0, bs58 0.5.1, sha2 0.11.3, getrandom 0.4.4; dev: proptest 1.12; all checked with `scripts/crate-info.sh`, MSRV <= 1.90, `cargo deny check` ok). All section 9 vectors are asserted byte-exact in `tests/vectors.rs`; JSON-RPC/ZK/send flows in `tests/rpc.rs`, `tests/send_token.rs` (wiremock); amount properties in `tests/amount_prop.rs`.

Deviations / choices:
- `zeroize` not added as a direct dep: secrets use `secrecy::SecretBox`/`SecretString`, and dalek's `SigningKey` zeroizes on drop (default feature).
- No `preserve_order`: `ExtraInfo` is an insertion-ordered list serialised by hand (JS spread semantics: re-inserted keys keep their position).
- `TokenAmount` (u128 base units) replaces the bare `u64`; `From<u64>` = whole tokens; `FromStr` accepts decimal strings with <= 6 decimals (checked arithmetic, no f64).
- Retry rule: only when the rejected tx used a *cached* key/proof (a fresh proof that is rejected is returned as `TxRejected` immediately); the retry regenerates key + proof and re-reads the pending nonce.
- `TokenSender::send_token` takes the `id_token` per call (no dependency on `mezon-sdk`); `invalidate()` drops the cache.
- Response `id` is checked against the request id when present.

Open items: O1-O5 above unchanged; wiring into `mezon_sdk::Client` (Session must expose `id_token`, invalidate on refresh) is pending; type 1 has no high-level helper (`TxMsg::sign` supports it); no live-network test yet (O3).
