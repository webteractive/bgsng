# bgsng

Rust CLI for the Bugsnag Data Access API. The README covers usage; this file covers working on it.

## Rules

- **The spec is the source of truth.** `spec/data-access-api.json` is embedded and drives the command tree. Don't hand-write a command for an operation the spec has; add a name override in `src/names.rs` or a shortcut in `src/cli/shortcuts.rs` instead. Refresh it with `scripts/update-spec.sh`.
- **No secret leaves the Keychain.** The token is a `Secret` (zeroized, Debug and Display print `[redacted]`). Never log, print or write it to a file, a test fixture or the config. `describe()` and error messages mask it as `***`. The config file accepts only `project`, `org` and `base-url`.
- **Debug builds and the Keychain.** An unsigned or ad-hoc binary gets a Keychain access prompt after every rebuild. Use `scripts/build-dev.sh` (Developer ID signed) to try anything against the real token. Tests use `MemoryStore` and never touch the Keychain.
- **Gates before every commit:** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`. After a dependency change, also `cargo deny check`.
- **Tests first.** CLI behaviour is tested in `crates/bgsng/tests/cli.rs` against `httpmock`, through `dispatch` with a test `Ctx`.
- **Keep the README in step** with every change to commands, flags, exit codes, config keys or environment variables.
