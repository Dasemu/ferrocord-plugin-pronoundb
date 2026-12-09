#!/usr/bin/env bash
# Cloud sessions start from a fresh clone: install what tests and lint need.
set -euo pipefail
[ "${CLAUDE_CODE_REMOTE:-}" = true ] || exit 0
cd "$CLAUDE_PROJECT_DIR"
rustup component add rustfmt clippy
rustup target add wasm32-unknown-unknown
cargo fetch
