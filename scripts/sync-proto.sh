#!/usr/bin/env bash
# Vendor the upstream protocol definitions and record the exact commit in PROTO_LOCK.
set -euo pipefail
ref="${1:-main}"
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
git clone --quiet --filter=blob:none https://github.com/mezonai/mezon-protocol "$tmp/p"
git -C "$tmp/p" checkout --quiet "$ref"
dst="$root/crates/mezon-protocol/proto"
cp "$tmp/p/api/api.proto" "$dst/api/api.proto"
cp "$tmp/p/rtapi/realtime.proto" "$dst/rtapi/realtime.proto"
sha="$(git -C "$tmp/p" rev-parse HEAD)"
printf 'repo: https://github.com/mezonai/mezon-protocol\ncommit: %s\ndate: %s\n' "$sha" "$(git -C "$tmp/p" log -1 --format=%cI)" > "$root/crates/mezon-protocol/PROTO_LOCK"
echo "vendored mezon-protocol @ $sha"
echo "next: just ci   (then review the generated-API diff and update docs/03-protocol.md if wire behaviour changed)"
