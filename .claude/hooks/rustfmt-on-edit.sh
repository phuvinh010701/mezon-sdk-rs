#!/usr/bin/env bash
# PostToolUse hook: keep edited .rs files rustfmt-clean. Never blocks the agent.
set -uo pipefail
f="$(python3 -I -c 'import json,sys; print(json.load(sys.stdin).get("tool_input",{}).get("file_path",""))' 2>/dev/null)"
case "$f" in
  *.rs) export PATH="/opt/homebrew/opt/rustup/bin:$PATH"; rustfmt --edition 2024 "$f" >/dev/null 2>&1 || true ;;
esac
exit 0
