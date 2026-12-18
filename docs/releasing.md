# Releasing

A merge to `main` runs CI, then release-plz opens or updates a **release PR** (version bump and changelog,
from Conventional Commits). Merging that PR publishes the changed crates, tags them and creates GitHub releases.

## One-time setup

1. Confirm the licence of the vendored `.proto` files (docs/08-open-questions.md, Q10). A published crate
   cannot be deleted, only yanked.
2. Publish the first version by hand (Trusted Publishing cannot create a new crate):
   `cargo login`, then `cargo publish --workspace`. Tag it: `git tag mezon-protocol-v0.1.0`,
   `mezon-mmn-v0.1.0`, `mezon-sdk-v0.1.0`, and push the tags.
3. On crates.io, for **each** of the three crates, add a Trusted Publisher: GitHub, this repository,
   workflow `release-plz.yml`, environment `release`.
4. On GitHub: create the environment `release`, and under Settings → Actions → General allow
   "Read and write permissions" and "Allow GitHub Actions to create and approve pull requests".

## Notes

- A release PR opened with the default `GITHUB_TOKEN` does not start PR checks. CI still runs on `main`
  before anything is published. To get checks on the PR, use a GitHub App token
  (<https://release-plz.dev/docs/github/token>).
- Pre-1.0, a breaking change bumps the minor version.
