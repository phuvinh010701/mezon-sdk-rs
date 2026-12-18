# ADR-0014: release-plz, semver-checks, trusted publishing

Status: Accepted · Date: 2026-12-18

**Decision.** Conventional Commits → release-plz opens a release PR (changelog + version bump), runs `cargo-semver-checks`; merge triggers publish via crates.io Trusted Publishing (OIDC, job with `environment` + `id-token: write`). Pre-1.0: breaking changes bump the minor. Crates stay `publish = false` until their milestone exit criteria.
