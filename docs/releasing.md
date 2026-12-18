# Branches and releases

- Work on `dev` (directly or through PRs into `dev`). Never commit to `main`.
- A push to `dev` runs CI. When it passes, CI **fast-forwards `main`** to the same commit, so `main` never
  has a commit that `dev` lacks.
- release-plz keeps a **release PR into `dev`** (version bump and changelog, from Conventional Commits).
  Merging it moves `main` and publishes the new versions, with tags and GitHub releases.

## One-time setup

1. crates.io, for **each** of `mezon-protocol`, `mezon-mmn`, `mezon-sdk`: Settings → Trusted Publishing →
   GitHub, this repository, workflow `release-plz.yml`, environment `release`.
2. GitHub → Settings → Actions → General: allow "GitHub Actions to create and approve pull requests".
3. Only if the ruleset on `main` requires pull requests, a deploy key for moving `main`:
   `ssh-keygen -t ed25519 -N '' -C mezon-sdk-rs-promote -f promote_key`, add `promote_key.pub` under
   Settings → Deploy keys with write access, add the content of `promote_key` as the Actions secret
   `MAIN_DEPLOY_KEY`, then delete both files.
4. Ruleset for `main`: target branch `main`; keep "restrict deletions" and "block force pushes"; leave "require a pull
   request" off, or add **Deploy keys** to the bypass list (step 3). Never merge into `main` with the GitHub
   button: squash, rebase and merge commits all make `main` diverge from `dev`.

## Notes

- A release PR opened with the default `GITHUB_TOKEN` does not start PR checks. CI still runs on `dev` after
  the merge, before `main` moves or anything is published.
- Pre-1.0, a breaking change bumps the minor version.
- A new crate must be published by hand once before Trusted Publishing works for it.
