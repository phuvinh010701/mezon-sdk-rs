---
name: port-module
description: Port one capability from mezon-sdk-python to mezon-sdk-rs the evidence-driven way (read Python + TS reference + proto, write fixtures/tests first, implement, update parity matrix). Use when asked to port/implement a row of docs/parity/matrix.md.
---

1. Pick the row in `docs/parity/matrix.md`; confirm its milestone prerequisites are ✅. Mark 🟨.
2. Read, in this order: the `.proto` messages involved → `docs/03-protocol.md` → the TypeScript reference (`mezonai/mezon-js`, packages/mezon-sdk) → the Python code (`../mezon-sdk-python`). Check `docs/01` for the W-items that touch this area and do NOT port them.
3. List unknowns; resolve or add to `docs/08-open-questions.md`. Never guess wire behaviour.
4. Write tests first (fixtures per `docs/05`; proptest for index/ID maths). Use the mock server for socket flows.
5. Implement under the lint rules (no unwrap/panic/println; typed errors; bounded channels; tasks under the tracker).
6. Rustdoc with a compiling example for each public item. Run the `verify` skill.
7. Update the matrix row (✅ + test file path + notes about divergences) and any ADR whose status changed.
