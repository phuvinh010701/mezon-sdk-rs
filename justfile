set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# Fast inner loop
check:
    cargo check --workspace --all-targets --all-features

fmt:
    cargo fmt --all

# Everything CI runs, in CI order. Run before declaring any task done.
ci: fmt-check lint test doc deny typos

fmt-check:
    cargo fmt --all --check

lint:
    cargo clippy --workspace --all-targets --all-features -- -D warnings

test:
    cargo nextest run --workspace --all-features --profile ci
    cargo test --workspace --all-features --doc

doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features

deny:
    cargo deny check

typos:
    typos

# Feature-powerset compile check (needs cargo-hack)
hack:
    cargo hack check --workspace --feature-powerset --no-dev-deps

# Public API breaking-change check against last release (needs cargo-semver-checks)
semver:
    cargo semver-checks check-release --workspace

coverage:
    cargo llvm-cov nextest --workspace --all-features --lcov --output-path lcov.info

# Re-vendor .proto files and update PROTO_LOCK
sync-proto ref="main":
    scripts/sync-proto.sh {{ref}}

# Print current crates.io facts for a crate (see docs/06-research-protocol.md)
crate name:
    scripts/crate-info.sh {{name}}
