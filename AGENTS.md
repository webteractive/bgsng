# bgsng

Rust CLI and stdio MCP server for the Bugsnag Data Access API. The README covers usage; this file covers working on it.

This is the one instruction file for every agent. Claude Code (v2.1.281 or later) reads it directly, so the repo has no `CLAUDE.md`. Don't add one, nor `.claude/CLAUDE.md` or `CLAUDE.local.md`: by default any of them makes Claude Code ignore this file.

## Rules

- **The spec is the source of truth.** `spec/data-access-api.json` is embedded and drives the command tree. Don't hand-write a command for an operation the spec has; add a name override in `crates/bgsng/src/names.rs` or a shortcut in `crates/bgsng/src/cli/shortcuts.rs` instead. Refresh it with `scripts/update-spec.sh`.
- **The token stays sealed.** It is a `Secret` (zeroized, Debug and Display print `[redacted]`) and is stored only by `credentials::FileStore`: XChaCha20-Poly1305 in `~/.config/bgsng/credentials`, key in `~/.config/bgsng/key`, both 0600 in a 0700 folder. Never log, print or write it anywhere else: not a plain file, a test fixture or the config. `describe()` and error messages mask it as `***`. Bugsnag's own secrets in responses (project and organization API keys, regenerated auth tokens, integration settings, event auth headers, the same names inside text that holds JSON (`render::redact_json_text`), and credentials `scrub::scrub` recognises by shape in any text) print as `[redacted]` unless `--show-secrets` is given: `render::redact_secrets` runs in `cli::show` and the `error` shortcut, and any new output path must call it too. `scrub` matches only shapes that are credentials by construction; never add an entropy or "random-looking" rule, which would hide error ids, commit SHAs and fingerprints. `--show-secrets` is refused (exit 2) unless `ctx.secrets_allowed` (stdin is a terminal and no variable in `ctx::AGENT_VARS` is set) and `/bin/ps` shows no program in `ctx::AGENT_PROGRAMS` above `ctx.pid` (`ctx::agent_ancestor`, which fails closed on an unreadable table, a missing parent or a cycle); when an agent drives bgsng, secrets are always hidden. Tests that need it set `ctx.secrets_allowed = true`, `ctx.pid` and a fake `ctx.runner` answering `/bin/ps`. The config file accepts only `project`, `org` and `base-url`. Tests use `MemoryStore`, or a `FileStore` in a temp dir, and never touch the real `~/.config/bgsng`.
- **Gates before every commit:** `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`. After a dependency change, also `cargo deny check`.
- **Keep the installed binary current.** After every change to the code, `Cargo.toml`/`Cargo.lock`, the spec or the build scripts, once the gates pass, run `scripts/build-dev.sh && scripts/install-dev.sh` to replace `~/.local/bin/bgsng`. Then check that `bgsng --version` reports the commit `git rev-parse --short HEAD` gives and today's build date. The version shows `HEAD`'s commit even when there are uncommitted changes, so rebuild after committing as well. Don't call a change done while the installed copy is behind. Docs-only changes don't need it.
- **Tests first.** CLI behaviour is tested in `crates/bgsng/tests/cli.rs` against `httpmock`, through `dispatch` with a test `Ctx`.
- **The MCP front end** (`bgsng mcp`, stdio, `crates/bgsng/src/mcp/`) has 1:1 feature parity with the CLI: tools are derived from `cli::root()`, so a new command or flag is a new tool or argument with no MCP code, and tests in `mcp/tools.rs` fail when a command or arg has no tool. Parity keeps the guards: bodies are inline JSON (no `@file` or stdin), the base URL is pinned at server start and is never a tool argument, the token is never a tool argument or result, and `--show-secrets` is never a tool argument and is refused by `bgsng mcp` itself, while every tool call runs with `secrets_allowed` off, so a result never holds an API key or token. Destructive calls, and the MCP-only ones in `mcp/confirm.rs` (token removal or replacement, self-update, changing the configured base URL, raw writes that match no spec operation), ask the human through MCP elicitation, and are refused when the client can't elicit unless the server was started with `--allow-destructive`. That flag never approves a base-URL change. Detection fails closed for an untrusted caller: treat anything an agent could use to hide a delete (query parameters, unmatched paths) as destructive. MCP behaviour is tested in `crates/bgsng/tests/mcp.rs`.
- **No releases unless asked.** Do not run `scripts/release.sh`, tag, or publish unless a release is explicitly asked for.
- **Nothing personal ships.** Dev and release builds remap the builder's folders out of embedded source paths (`use_private_paths` in `scripts/build-env.sh`), and on a release build `scripts/check-private.sh` must pass on the binary before it is published. Never put a home path, username, email, hostname, certificate or credential in the repo or a commit message; `.gitignore` refuses the usual key and certificate files.
- **No Apple code signing.** bgsng is not Developer ID signed or notarized, and no Keychain item depends on who signed it; the linker's ad-hoc signature is all Apple Silicon needs. Don't add `codesign`, notarization or the macOS Security framework back without being asked. Releases are instead signed with `ssh-keygen -Y sign` (namespace `bgsng-release`) using an ed25519 key file outside the repo (`BGSNG_RELEASE_KEY_FILE`, default `~/.config/bgsng-release/release-ed25519`). Its public half is `RELEASE_KEY` in both `install.sh` and `update.rs`; `tests/install_sh.rs` keeps them equal. Never commit, print or read out the private key.
- **When releasing is wanted**, releases go through `scripts/release.sh <version>` (the arm64 binary, its checksum and its signature on a GitHub release; no archive). It makes no commits: commit and push the `Cargo.toml` version bump first, and review everything since the last tag for security issues before running it. Never tag or publish by hand. `install.sh` and `bgsng self-update` download published releases straight from the public release page, with no login and no `gh`, and verify the checksum, then the signature against `RELEASE_KEY`, before running anything, then that the binary reports the tag's version.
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
Commit development work straight to main. Never create a feature branch or a git worktree unless the maintainer explicitly asks for one, even when a skill (superpowers worktrees, executing-plans, finishing-a-development-branch) says to. This changes where commits land, not whether to ask: committing and pushing still need the maintainer's OK.

### Rules index

No rules recorded yet.
<!-- hydra:rules:end -->
