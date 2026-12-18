# Documentation index

Read in this order when starting:

| # | Doc | Purpose |
|---|-----|---------|
| 00 | [charter](00-charter.md) | Goals, non-goals, quality bars, definition of done |
| 01 | [Python SDK analysis](01-python-sdk-analysis.md) | What exists, what is wrong with it, what we do instead |
| 02 | [architecture](02-architecture.md) | Crates, task topology, state machines, public API sketch |
| 03 | [protocol](03-protocol.md) | Wire facts (auth, websocket framing, cid, raw frames) and what is still unverified |
| 04 | [tech stack](04-tech-stack.md) | Verified crate versions + selection rationale (dated) |
| 05 | [testing strategy](05-testing-strategy.md) | Test pyramid, fixtures, mock server, differential testing |
| 06 | [research protocol](06-research-protocol.md) | **Mandatory** procedure before adopting/upgrading any dependency or pattern |
| 07 | [roadmap](07-roadmap.md) | Milestones M0–M8 with exit criteria |
| — | [releasing](releasing.md) | Work on `dev`, CI fast-forwards `main` and releases |
| 08 | [open questions](08-open-questions.md) | Unknowns and risks that need a spike or an answer from Mezon |
| – | [ADRs](adr/) | One decision per file; status Accepted or Proposed (needs spike) |
| – | [parity matrix](parity/matrix.md) | Every Python public capability → Rust status |
