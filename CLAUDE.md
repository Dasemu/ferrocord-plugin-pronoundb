# PronounDB (Ferrocord plugin)

## Overview

Shows people's pronouns from PronounDB under their messages.

Rust/wasm plugin for [Ferrocord](https://github.com/FerroApps/Ferrocord) built against the SDK git
dependency. Keep permissions minimal and never send anything on the user's behalf unless the
plugin's purpose says so. See `README.md` and `CONTRIBUTING.md`.

## Commands

- `cargo fmt --check`
- `cargo clippy --target wasm32-unknown-unknown --lib -- -D warnings`
- `cargo clippy --all-targets -- -D warnings`
- `./build.sh`
- `PRONOUNDB_EXPECT_WASM=1 cargo test`
- `./build.sh` builds `dist/<id>-<version>.ferroplug` (+ `.sha256`); `cargo test` loads it, so build first

## Git workflow

```
feat/* ─┐
fix/*  ─┴─► development ──(release PR)──► main
                            hotfix/* ───► main
```

- `main` holds released code; `development` is the integration branch and the default branch.
  Both are protected: no deletion, no force push, no direct commits. Changes land only through
  PRs with green CI.
- New work: branch from `development` as `feat/<topic>` or `fix/<topic>` and open the PR against
  `development`. This also applies to Claude Code worktrees and cloud sessions: never use
  `claude/*` or other prefixes, and never target `main` from a feature branch.
- Urgent production fix: branch from `main` as `hotfix/<topic>` and open the PR against `main`.
  CI merges `main` back into `development` afterwards.
- Release: PR from `development` to `main`, merged with a merge commit (no squash or rebase).
- Head branches are deleted automatically after the merge.
- CI (`.github/workflows/ci.yml`, job `ci`) runs lint, tests and build on every push to every
  branch and on every PR. It must pass before merging.
- Versioning is automatic (`.github/workflows/version.yml`), `X.Y.Z` starting at `1.0.0`:
  a merge into `development` bumps Z; `development` → `main` bumps Y and resets Z; `hotfix/*` →
  `main` bumps Z. Every bump on `main` is tagged `vX.Y.Z`. X is only bumped by hand, in a PR that
  edits the files listed in `.github/version-files`. Never change the version otherwise, and leave
  `version-bot` commits alone.
- Packages: `.github/workflows/release.yml` builds the `.ferroplug` package on every `vX.Y.Z` tag (every merge into `main`) and attaches it to the release.
- The version lives in `Cargo.toml`; the workflows stamp the same version into `plugin.toml` (CI and release), so do not edit `plugin.toml`'s `version` by hand.
