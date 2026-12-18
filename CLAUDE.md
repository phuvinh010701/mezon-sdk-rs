@AGENTS.md

## Claude Code specifics

- A PostToolUse hook runs `rustfmt` on any `.rs` file you edit; re-read before a second edit if the file looks reformatted.
- Prefer the skills in `.claude/skills/`: `verify` (run the CI gate and report), `research-crate`, `port-module`, `sync-proto`.
- Delegate independent research (crate comparison, reading the TS/Go reference) to parallel subagents; keep implementation
  and review in separate passes (a reviewer must not be the author).
- The reference repos are not vendored. To read them: `git clone --depth 1 https://github.com/mezonai/mezon-js` (also
  `mezon-protocol`, `mmn-sdk`, `mezon-go-sdk`, `mezon-java-sdk`) into a scratch directory, and the Python SDK is at
  `../mezon-sdk-python`.
