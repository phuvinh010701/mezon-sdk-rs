---
name: verify
description: Run the full CI gate (just ci) for mezon-sdk-rs and report evidence. Use before claiming any task is done, before commit/PR, or when asked to "verify", "run CI", "check everything".
---

1. `export PATH=/opt/homebrew/opt/rustup/bin:$PATH` (macOS Homebrew rustup is keg-only).
2. Run `just ci`. If a tool is missing: `brew install just cargo-nextest cargo-deny typos-cli`.
3. On failure, fix the root cause (never `#[allow]` without a comment explaining why; never weaken lints/tests). Re-run until green.
4. Also run `just hack` if you changed Cargo features.
5. Report: the last ~15 lines of output, test count, and anything skipped. If a gate could not run, say so explicitly.
6. Review pass must be separate from the authoring pass: for non-trivial changes hand the diff to a reviewer subagent (correctness, API/semver impact, docs/parity matrix updated).
