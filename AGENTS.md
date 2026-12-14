# bgsng

Rust CLI for the Bugsnag Data Access API. The README covers usage; this file covers working on it.

This is the one instruction file for every agent. Claude Code (v2.1.281 or later) reads it directly, so the repo has no `CLAUDE.md`. Don't add one, nor `.claude/CLAUDE.md` or `CLAUDE.local.md`: by default any of them makes Claude Code ignore this file.

## Rules

- **The spec is the source of truth.** `spec/data-access-api.json` is embedded and drives the command tree. Don't hand-write a command for an operation the spec has; add a name override in `crates/bgsng/src/names.rs` or a shortcut in `crates/bgsng/src/cli/shortcuts.rs` instead. Refresh it with `scripts/update-spec.sh`.
- **No secret leaves the Keychain.** The token is a `Secret` (zeroized, Debug and Display print `[redacted]`). Never log, print or write it to a file, a test fixture or the config. `describe()` and error messages mask it as `***`. The config file accepts only `project`, `org` and `base-url`.
- **Debug builds and the Keychain.** An unsigned or ad-hoc binary gets a Keychain access prompt after every rebuild. Use `scripts/build-dev.sh` (Developer ID signed) to try anything against the real token. Tests use `MemoryStore` and never touch the Keychain.
- **Gates before every commit:** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`. After a dependency change, also `cargo deny check`.
- **Keep the installed binary current.** After every change to the code, `Cargo.toml`/`Cargo.lock`, the spec or the build scripts, once the gates pass, run `scripts/build-dev.sh && scripts/install-dev.sh` to replace `~/.local/bin/bgsng`. Then check that `bgsng --version` reports the commit `git rev-parse --short HEAD` gives and today's build date. The version shows `HEAD`'s commit even when there are uncommitted changes, so rebuild after committing as well. Don't call a change done while the installed copy is behind. Docs-only changes don't need it.
- **Tests first.** CLI behaviour is tested in `crates/bgsng/tests/cli.rs` against `httpmock`, through `dispatch` with a test `Ctx`.
- **The MCP front end** (`bgsng mcp`, stdio, `crates/bgsng/src/mcp/`) has 1:1 feature parity with the CLI: tools are derived from `cli::root()`, so a new command or flag is a new tool or argument with no MCP code, and tests in `mcp/tools.rs` fail when a command or arg has no tool. Parity keeps the guards: bodies are inline JSON (no `@file` or stdin), the base URL is pinned at server start and is never a tool argument, and the token is never a tool argument or result. Destructive calls, and the MCP-only ones in `mcp/confirm.rs` (token removal or replacement, self-update, changing the configured base URL, raw writes that match no spec operation), ask the human through MCP elicitation, and are refused when the client can't elicit unless the server was started with `--allow-destructive`. That flag never approves a base-URL change. Detection fails closed for an untrusted caller: treat anything an agent could use to hide a delete (query parameters, unmatched paths) as destructive. MCP behaviour is tested in `crates/bgsng/tests/mcp.rs`. Design: `docs/superpowers/specs/2026-12-10-bgsng-design.md` (Phase 2).
- **bgsng is internal for now: no releases.** Each Mac builds from a clone with `scripts/build-dev.sh && scripts/install-dev.sh`. Do not run `scripts/release.sh`, tag, or publish unless a release is explicitly asked for.
- **Nothing personal ships.** Dev and release builds remap the builder's folders out of embedded source paths (`use_private_paths` in `scripts/signing.sh`), and on a release build `scripts/check-private.sh` must pass on the binary before it is signed. Never put a certificate name, Team ID, Apple ID, notary credential or signing file in the repo; `.gitignore` refuses the usual signing files.
- **When releasing is wanted**, releases go through `scripts/release.sh <version>` (the signed, notarized arm64 binary and its checksum on a GitHub release; no archive). It makes no commits: commit and push the `Cargo.toml` version bump first, get a GO from `/prepare-for-release` and the release-review gate, run push-scan, then run it. Never tag or publish by hand. `install.sh` and `bgsng self-update` install published releases through `gh` and verify checksum, Developer ID signature, identifier and team, and that the binary reports the tag's version.
- **Keep the README in step** with every change to commands, flags, exit codes, config keys or environment variables.

<!-- hydra:rules:start -->
## Rules

Always-on rules are inlined below. The rest are lazy-loaded. **Before you enter plan mode, run a command, or create/edit a file, you MUST
first:** find the index rows whose trigger, glob, or command covers what you are
about to do and read those rule files, then run
`grep -rin '<keyword>' .hydra/rules` to catch what the index alone misses. Do not act
until you are following every matching rule.

Project rules override global rules on conflict.

### Always applies

#### Dev Workflow

##### Dev work stays on main
Commit development work straight to main. Never create a feature branch or a git worktree unless the maintainer explicitly asks for one, even when a skill (superpowers worktrees, executing-plans, finishing-a-development-branch) says to. This changes where commits land, not whether to ask: committing and pushing still need his OK (the maintainer, 2026-12-14).

### Rules index

No rules recorded yet.
<!-- hydra:rules:end -->
