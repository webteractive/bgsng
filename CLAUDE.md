# bgsng

Rust CLI for the Bugsnag Data Access API. The README covers usage; this file covers working on it.

## Rules

- **The spec is the source of truth.** `spec/data-access-api.json` is embedded and drives the command tree. Don't hand-write a command for an operation the spec has; add a name override in `src/names.rs` or a shortcut in `src/cli/shortcuts.rs` instead. Refresh it with `scripts/update-spec.sh`.
- **No secret leaves the Keychain.** The token is a `Secret` (zeroized, Debug and Display print `[redacted]`). Never log, print or write it to a file, a test fixture or the config. `describe()` and error messages mask it as `***`. The config file accepts only `project`, `org` and `base-url`.
- **Debug builds and the Keychain.** An unsigned or ad-hoc binary gets a Keychain access prompt after every rebuild. Use `scripts/build-dev.sh` (Developer ID signed) to try anything against the real token. Tests use `MemoryStore` and never touch the Keychain.
- **Gates before every commit:** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`. After a dependency change, also `cargo deny check`.
- **Tests first.** CLI behaviour is tested in `crates/bgsng/tests/cli.rs` against `httpmock`, through `dispatch` with a test `Ctx`.
- **The planned MCP front end** must not hand its callers what the CLI trusts its own user with: no `--body @file` or stdin bodies, no base URL override, and every destructive call still behind confirmation.
- **bgsng is internal for now: no releases.** Each Mac builds from a clone with `scripts/build-dev.sh && scripts/install-dev.sh`. Do not run `scripts/release.sh`, tag, or publish unless a release is explicitly asked for.
- **Nothing personal ships.** Release builds remap the builder's folders out of embedded source paths (`use_private_paths` in `scripts/signing.sh`), and `scripts/check-private.sh` must pass on the binary before it is signed. Never put a certificate name, Team ID, Apple ID, notary credential or signing file in the repo; `.gitignore` refuses the usual signing files.
- **When releasing is wanted**, releases go through `scripts/release.sh <version>` (the signed, notarized arm64 binary and its checksum on a GitHub release; no archive). It makes no commits: commit and push the `Cargo.toml` version bump first, get a GO from `/prepare-for-release` and the release-review gate, run push-scan, then run it. Never tag or publish by hand. `install.sh` and `bgsng self-update` install published releases through `gh` and verify checksum, Developer ID signature, identifier and team, and that the binary reports the tag's version.
- **Keep the README in step** with every change to commands, flags, exit codes, config keys or environment variables.
