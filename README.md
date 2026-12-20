# bgsng

A command-line client and stdio MCP server for the Bugsnag Data Access API. It signs in once with a personal auth token kept in an encrypted file under `~/.config/bgsng`, so it does not need the repeated browser sign-in the hosted Bugsnag MCP asks for.

The command tree is built at startup from Bugsnag's official OpenAPI spec, which is embedded in the binary. Every operation the API offers is a command, and the token's own permissions decide which calls succeed. A few shortcuts cover daily triage.

## Install

bgsng runs on macOS on Apple Silicon.

From a release:

```sh
curl -fsSL https://raw.githubusercontent.com/webteractive/bgsng/main/install.sh | bash
bgsng self-update            # later: replace it with the newest release (--check only reports)
```

`install.sh` downloads the newest release into `~/.local/bin`. A release is the binary itself plus its SHA-256 checksum and a signature, so there is nothing to unpack. Releases carry no Apple code signature and are not notarized. `install.sh` and `self-update` download it straight from this repository's public release page over https, with no login and no other tool to install. Files they download are not marked as quarantined, so macOS runs them; a copy downloaded in a browser is quarantined and macOS refuses to open it, so install with the script instead. Before the binary ever runs, both check the checksum (the download is whole) and the signature, an `ssh-keygen -Y sign` signature in the `bgsng-release` namespace, against the release key's public half that they carry (it was made with that key, so someone who can only publish a release cannot pass off a build of their own). Then they check that the binary reports the release's exact version (so an older build under a newer tag cannot roll you back). They replace nothing when a check fails. The script itself comes from this repository's `main` branch, so a first install trusts whoever can push there; after that, `self-update` uses the key already built into your copy. `self-update` will not replace a cargo build under `target/`.

From source, with Rust (rustup picks up the pinned 1.92 from `rust-toolchain.toml`):

```sh
git clone https://github.com/webteractive/bgsng.git
cd bgsng
scripts/build-dev.sh     # release build into dist/bgsng
scripts/install-dev.sh   # copies it to ~/.local/bin and prints the version
```

To update a source install, `git pull` and run the two scripts again. `cargo install --git https://github.com/webteractive/bgsng bgsng` works too, but its binary does not remap your home folder out of the paths Rust embeds.

## Sign in

Create a personal auth token in Bugsnag (Settings → My account → Personal auth tokens), then:

```sh
bgsng auth login              # paste the token at a hidden prompt
bgsng auth login --from-env   # or import BUGSNAG_AUTH_TOKEN from this shell
bgsng auth status             # where the token comes from and whether Bugsnag accepts it
bgsng auth logout             # remove the stored token and its key
```

The token is stored in `~/.config/bgsng/credentials`, encrypted with XChaCha20-Poly1305 under a random key in `~/.config/bgsng/key`. Both files are readable only by you (0600, in a 0700 folder), and bgsng refuses to read either if other users can. The key sits beside the file it unlocks, so this keeps the token out of anything that sees the credentials file alone, such as a `cat`, a grep or a copy of that one file. It does not protect the token from a program running as you that reads both files. Sign in on each Mac. `BGSNG_TOKEN` in the environment overrides the stored token for one run (CI, or a different account). bgsng never prints the token: dry runs and errors show `token ***`.

## Shortcuts

```sh
bgsng orgs
bgsng projects [--org NAME|ID]
bgsng errors [--project NAME|ID] [--status open|fixed|snoozed|ignored] [--since 7d] [--filter FIELD:TYPE:VALUE]
bgsng error ERROR_ID          # the error plus a summary of its latest event
bgsng events ERROR_ID
bgsng event EVENT_ID
bgsng comment ERROR_ID "Fixed in #123"
bgsng fix|ignore|open ERROR_ID
bgsng snooze ERROR_ID --for 7d | --occurrences N [--hours H] | --users N   # exactly one rule
```

`--project` and `--org` take an id, a name or a slug (`storefront`, `"Mobile App"`). A 24-character hex value is used as an id without a lookup. Anything else is matched case-insensitively against every organization the token can see. When several projects share a name, bgsng lists them with their ids and organizations and asks you to choose. An organization whose projects the token may not list is skipped, and named if no project matches. When no organization is given and the token sees only one, bgsng uses that one.

## Every operation

```sh
bgsng ops                       # all 141 operations: group, command, method, path
bgsng ops --search comment
bgsng errors --help             # the shortcut flags plus every errors operation
bgsng errors list --project-id storefront --sort last_seen --direction desc
bgsng projects list-project-releases --project-id storefront --json
```

Commands are grouped by the spec's tags: `current-user`, `errors`, `integrations`, `organizations`, `projects` and `scim`. Command names are the operation ids in kebab case, with short names for the common ones (`errors list`, `errors show`, `errors update`, `projects show`). Path and query parameters become flags. Body fields become flags too, or pass the whole body with `--body '{...}'`, `--body @file.json` or `--body -` (stdin).

`errors` and `projects` work both ways. With no operation, `bgsng errors` runs the shortcut; `bgsng errors list` runs the spec operation. The shortcut flags (`--project`, `--status`, `--since`, `--filter`, `--org`) belong to the bare form only; global flags such as `--json` work in either position.

For anything else there is the raw form, which gets the same safety checks:

```sh
bgsng api GET /user/organizations --query admin=true
bgsng api PATCH /projects/ID/errors/ID --body '{"operation":"fix"}'
```

## Filters, paging, output

- **Filters:** `--filter error.status:eq:open` (repeatable) becomes Bugsnag's `filters[error.status][][type]=eq&filters[error.status][][value]=open`. Values may contain colons.
- **Paging:** one page by default. `--limit N` (1 or more) follows pages until N items, `--all` follows every page, `--per-page N` sets the page size (Bugsnag's maximum is 100). On HTTP 429 bgsng waits for `Retry-After` (at most 60 seconds) and retries up to three times. Next-page links are followed only to the same scheme, host and port as the first request; a link elsewhere stops with an error rather than sending the token there, and a link back to a page already fetched ends paging. `--dry-run` shows `per_page` as it would be sent.
- **Output:** a table sized to the terminal, or key/value lines for a single object. `--json` prints the raw response body, so it suits `jq` and agents. `--verbose` prints paging details to stderr.
- **Secrets in responses:** API keys, tokens, passwords and auth headers in a response print as `[redacted]`, in tables and `--json` alike: project and organization API keys, upload API keys, a regenerated auth token, integration passwords, and the `Authorization` and `Cookie` headers an app sends with an event. A field counts as secret when its name ends in `api_key`, `apikey`, `token`, `secret`, `secret_key`, `password`, `passwd`, `private_key`, `privatekey`, `authorization`, `auth`, `cookie`, `credential(s)`, `signature`, `session_id` or `auth_pw` (as in `PHP-AUTH-PW`), or starts with `password_hash_`, where Laravel's session keeps the user's password hash (any case, `-` read as `_`); true/false values, empty strings and `null` stay visible. Every value in an integration's settings (`configuration`) is hidden as well, keeping the setting names, because those hold webhook URLs and passwords under names no list can know. Text that holds JSON, such as the `snapshot` of a Livewire component, which carries a whole form's state, is searched by name the same way. Any other text loses credentials recognised by their shape: a password in a URL, the path of a Slack, Discord, Teams or Zapier webhook, URL parameters such as `key`, `sig` or `access_token`, `Bearer` and `Basic` credentials, JWTs, private-key blocks, and tokens with a known prefix (Slack `xox…-`, GitHub `ghp_`, Stripe `sk_live_`, AWS `AKIA`, Google `AIza` and others). A secret with neither a known name nor a known shape, such as a bare password in a field called `misc`, still prints: set your apps' Bugsnag redaction (`redactedKeys`, or `filters` in the Laravel package) so it never reaches Bugsnag. `--show-secrets` prints them as Bugsnag sent them, but only for a person typing at a terminal. Three checks must all pass, or it exits 2 before sending anything, so an agent, script or cron job always gets `[redacted]`: stdin is a terminal; no agent variable is set (`CLAUDECODE`, `CLAUDE_CODE_ENTRYPOINT`, `AI_AGENT`, `CODEX_SANDBOX`, `GEMINI_CLI`, `CURSOR_AGENT`, `OPENCODE`); and no agent program (`claude`, `codex`, `gemini`, `cursor-agent`, `opencode`, also when run by any version of `node`, `bun`, `deno` or `python`) is anywhere above bgsng in the process tree, which `/bin/ps` reports. The last check sees through a faked terminal and cleared variables; if the process table can't be read, the flag is refused. It is still a guard rail, not a lock: an agent that detaches a command from its own process tree could get past it, so keep the bgsng-only rule and permission denies for agents.
- **Dry run:** `--dry-run` prints the request with the token masked and sends nothing. It needs no token, and it skips name lookups, so a name stays in the printed URL.

## Safety

Destructive calls ask for confirmation at a terminal and need `--yes` otherwise. These are every `DELETE`, every `PUT` (it replaces the whole resource, such as a project's assignment rules or a SCIM user), a fixed list of operations such as data deletion requests and SCIM patches that can remove members, and error updates whose operation is `delete` or `discard`, whether that operation is in the body or the query string. A write with a query parameter the spec does not list for it asks too, since a server may read an oddly spelled one as `operation`. Without a terminal and without `--yes`, bgsng exits 5 and sends nothing. `bgsng api` normalises its path (dropping empty segments; refusing `.` and `..` segments, encoded ones such as `%2e%2e` too, encoded slashes or backslashes, `#`, and spaces or control characters) and matches it against the spec, so a raw call is checked the same way; a raw call no template matches is still treated as destructive when it is a `DELETE` or `PUT` or its body asks to delete or discard. Path values such as `--error-id` may not be `.` or `..`, and on a write may not contain slashes or backslashes (project and organization names may; they are looked up first).

Text from the API is shown with control and bidirectional characters escaped, so an error message cannot rewrite your terminal. bgsng never follows a redirect (it would replay the call, token included, somewhere nobody asked for); a 3xx is reported as an error. It stops reading a response past 64 MiB, and a `--body` from a file or stdin past 10 MiB; `--body @path` reads only regular files.

## Config

```sh
bgsng config set project storefront    # default for --project
bgsng config set org acme-corp  # default for --org
bgsng config set base-url URL      # e.g. a mock server; https, or http only to localhost
bgsng config get [KEY]
bgsng config unset KEY
```

The file is `~/.config/bgsng/config.toml`, or the path in `BGSNG_CONFIG`. It holds no secrets (the token is in `~/.config/bgsng/credentials` whatever `BGSNG_CONFIG` says) and rejects unknown keys. Because the token is sent to the base URL, every base URL (flag, `BGSNG_BASE_URL` or config) must be https; plain http is accepted only for localhost and loopback addresses. A base URL with a user name or password (`https://a@b`), spaces or control characters is refused, since it can read as one host and send to another. Precedence, highest first: flag, environment (`BGSNG_PROJECT`, `BGSNG_ORG`, `BGSNG_BASE_URL`), config file.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | OK |
| 1 | API error (4xx/5xx other than 401 and 429), `config get` of an unset key, or `self-update` found no release or refused a download (checksum, signature or version) |
| 2 | Usage: bad flag, missing value, unknown or ambiguous name |
| 3 | No token, or Bugsnag rejected it (401); also `auth status` and `doctor` when the token is missing or rejected |
| 4 | Still rate-limited after the retries |
| 5 | Destructive call not confirmed |
| 6 | Network failure, including `auth status` and `doctor` when Bugsnag cannot be reached, and `self-update` when GitHub cannot be |

## For agents and scripts

Add `--json` to any command. Results go to stdout. Errors go to stderr as `{"error":{"status":…,"message":…,"operation":…}}` and set the exit codes above. `bgsng ops --json` lists every operation with its group, command, method, path and whether it is destructive. `bgsng doctor --json` reports the version, base URL, config file, spec size and token state, without the token's value.

## MCP server

`bgsng mcp` serves every bgsng command as an MCP tool over stdio, using the same token, config and safety checks as the CLI. Register it with your client:

```sh
claude mcp add bgsng -- ~/.local/bin/bgsng mcp      # Claude Code
```

```toml
# Codex: ~/.codex/config.toml
[mcp_servers.bgsng]
command = "/Users/you/.local/bin/bgsng"
args = ["mcp"]
```

Keep the server name short (`bgsng`): Claude shows tools as `mcp__<server>__<tool>`, and the whole name must fit in 64 characters.

- **One tool per command.** bgsng's own commands take their path (`bgsng auth login` is `auth_login`, `bgsng self-update` is `self_update`). An API operation takes its command name (`get-organization-collaborator-project-access-counts` is `get_organization_collaborator_project_access_counts`), or its group and command when another operation or tool has the same command name (`errors list` is `errors_list`). Flags and arguments become tool arguments, `--all`, `--limit`, `--per-page`, `--dry-run` and `--verbose` included. `--show-secrets` is not, and `bgsng mcp --show-secrets` is refused: a result never holds an API key, token or password, even when the server was started from a terminal. `ops` maps operation ids to commands.
- **Results** are what `--json` prints. A usage error or a failed call comes back as a tool error, with the JSON error from stderr.
- **Bodies** are inline JSON; `@file` and stdin are not available.
- **The base URL** is fixed when the server starts (`bgsng mcp --base-url URL`, `BGSNG_BASE_URL`, then config). No tool can change it for the running server.
- **Signing in:** `auth_login` imports `BUGSNAG_AUTH_TOKEN` from the server's environment, as `auth login --from-env` does; the token is never a tool argument or in a result.
- **Confirmation:** destructive tools (the same ones the CLI confirms) ask you through your client before anything is sent. So do `auth_logout`, `auth_login` when a token is already stored, `self_update` (but not `check`) setting or removing the configured `base-url`, which later runs send the token to (the prompt names the URL's real host), and an `api` write (POST or PATCH) whose path matches no known operation. A client that cannot ask gets a refusal; start the server with `bgsng mcp --allow-destructive` to allow those tools without asking, the MCP equivalent of `--yes`. That flag never covers a `base-url` change: only your own answer does. Cancelling a call while it waits for your answer counts as no.
- **Protocol:** MCP 2025-11-25 and earlier, over newline-delimited JSON-RPC. A 2026-07-28 client that also speaks the older protocol falls back to it.

## Updating the spec

```sh
scripts/update-spec.sh   # re-downloads spec/data-access-api.json and prints the operation count
cargo test --workspace   # tests pin the shortcut operations and the command names
```

`spec/data-access-api.json` is SmartBear's Bugsnag Data Access API description, as published on SwaggerHub. It belongs to SmartBear and is included, pretty-printed but otherwise unchanged, so the binary can build its commands offline; see `spec/README.md`.

## Releasing

Releases are signed with an ed25519 key file kept outside the repository, `~/.config/bgsng-release/release-ed25519` unless `BGSNG_RELEASE_KEY_FILE` names another. Its public half is `RELEASE_KEY` in `install.sh` and `crates/bgsng/src/update.rs`, and a test keeps the two equal. Losing the key means changing both: installs of older versions would then refuse every new release, and their users would have to reinstall with `install.sh`.

1. Bump `version` in `Cargo.toml`, run `cargo update -p bgsng --offline`, then commit and push it like any change.
2. Review everything since the last release tag for security issues, and continue only once nothing is open.
3. Run:

```sh
scripts/release.sh 0.2.0
```

`release.sh` makes no commits. Before changing anything it checks the version is plain `x.y.z`, that the release key file is the key `install.sh` trusts, that the version matches `Cargo.toml`, that HEAD is a clean, pushed `main`, the tag is unused, the `gh` account can see the repository, and the repository is public (installs download without a login). Then it runs fmt, clippy, the tests and `cargo deny`, builds an arm64 binary with the builder's folders remapped out of its embedded source paths, refuses it if `scripts/check-private.sh` still finds the builder's home path, username, git email or hostname in it, writes the checksum, signs the binary and checks the signature the way `install.sh` will, and only then tags HEAD, pushes the tag, creates the GitHub release and installs the published build with `install.sh`. `git tag` makes a plain tag, which records no tagger.

## Security

Report a vulnerability privately through the repository's Security tab (Report a vulnerability), not in a public issue. See `SECURITY.md`.

## License

MIT; see `LICENSE`. The bundled API spec is SmartBear's (see Updating the spec).
