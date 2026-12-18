#!/usr/bin/env bash
# Usage: scripts/crate-info.sh <crate>
# Prints the facts to check before adopting a dependency. Never rely on remembered versions.
set -euo pipefail
c="${1:?crate name}"
J="$(curl -fsS -A "mezon-sdk-rs-dev-tooling" "https://crates.io/api/v1/crates/$c")" python3 -I - <<'PY'
import json, os
d = json.loads(os.environ["J"])
c = d["crate"]
v = d["versions"][0]
rows = [
    ("name", c["name"]),
    ("max_stable", f'{c.get("max_stable_version")} (newest {c["newest_version"]})'),
    ("updated_at", c["updated_at"][:10]),
    ("recent_dl", c["recent_downloads"]),
    ("license", v.get("license")),
    ("rust_version", f'{v.get("rust_version")} (MSRV of newest)'),
    ("yanked", v.get("yanked")),
    ("repository", c.get("repository")),
    ("docs", f'https://docs.rs/{c["name"]}/latest'),
    ("advisories", f'https://rustsec.org/packages/{c["name"]}.html'),
    ("reverse deps", f'https://crates.io/crates/{c["name"]}/reverse_dependencies'),
]
for k, val in rows:
    print(f"{k:<13} {val}")
print("\nNext: read the CHANGELOG/releases of the repository above for breaking changes since your assumed version.")
PY
