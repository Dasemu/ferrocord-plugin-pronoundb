# Contributing

- Pure logic (parsing, formatting, cache, batching) lives in `src/pronouns.rs` and
  `src/cache.rs` with unit tests; `src/lib.rs` is the glue to the host calls.
- Before a PR: `cargo fmt --check`,
  `cargo clippy --target wasm32-unknown-unknown --lib -- -D warnings`,
  `cargo clippy --all-targets -- -D warnings`, `./build.sh && cargo test`.
- Keep the permissions minimal and `network_hosts` exact. Branch from `development` as `feat/*` or `fix/*` and open the PR against `development`.
  The version is bumped automatically (see the Git workflow section in `CLAUDE.md`), never by hand.
- Conventional Commits (`feat:`, `fix:`, `docs:`, `test:`, `chore:`).
- No automatic messages, no logging of other people's content.
