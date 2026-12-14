# bgsng

A command-line client and stdio MCP server for the Bugsnag Data Access API. It signs in once with a personal auth token stored in the macOS Keychain, so it does not need the repeated browser sign-in the hosted Bugsnag MCP asks for.

The command tree is built at startup from Bugsnag's official OpenAPI spec, which is embedded in the binary. Every operation the API offers is a command, and the token's own permissions decide which calls succeed. A few shortcuts cover daily triage.

## Install

bgsng is internal and has no published release yet, so each Mac builds it from a clone. It needs Rust (rustup picks up the pinned 1.92 from `rust-toolchain.toml`) and runs on macOS.

```sh
git clone git@github.com:webteractive/bgsng.git ~/AI/bgsng
cd ~/AI/bgsng
scripts/build-dev.sh     # release build, signed with your Developer ID identity
scripts/install-dev.sh   # copies it to ~/.local/bin and prints the version
bgsng auth login         # the token lives in this Mac's Keychain, so sign in on each Mac
```

To update, `git pull` and run the two scripts again.

`build-dev.sh` signs with the single "Developer ID Application" identity in your keychain. If you have several, set `BGSNG_SIGN_IDENTITY=<sha1 hash>`. `--adhoc` builds unsigned when you have no certificate, but then the Keychain asks for access after every rebuild.

### Once releases exist

The release tooling is in place for when bgsng is published: `scripts/release.sh` (see Releasing), `./install.sh` to download the latest release into `~/.local/bin`, and `bgsng self-update [--check]` to replace an installed copy. Until a release is published they report that none was found. The repository is private, so both go through the [gh CLI](https://cli.github.com) logged in to an account that can see `webteractive/bgsng`.

A release is the signed binary itself plus its checksum, so there is nothing to unpack. Both check the download's SHA-256 checksum, then require an intact Developer ID signature carrying bgsng's identifier (`dev.webteractive.bgsng`, so another tool from the same team cannot pass as bgsng) from the same team as the copy already installed, then run the verified binary's `--version` and require the release's exact version (so an older build under a newer tag cannot roll you back), and replace nothing when a check fails. `self-update` will not replace a cargo build under `target/`, nor a copy that is not Developer ID signed (there is no team to check against); reinstall those with `install.sh`.

On a first install nothing on your Mac says who publishes bgsng yet. Set `BGSNG_TEAM_ID=<Apple team ID>` (ask whoever publishes the releases, and get it from them directly, not from the release page) to pin it, or run `install.sh` in a terminal: it then shows the certificate the download is signed with and installs only if you answer `y`. Without either, it refuses. Later installs and `self-update` pin the team of the copy already installed.

## Sign in

Create a personal auth token in Bugsnag (Settings → My account → Personal auth tokens), then:

```sh
bgsng auth login              # paste the token at a hidden prompt
bgsng auth login --from-env   # or import BUGSNAG_AUTH_TOKEN from this shell
bgsng auth status             # where the token comes from and whether Bugsnag accepts it
bgsng auth logout             # remove it from the Keychain
```

The token lives in the login Keychain under service `bgsng`, account `default`, and nowhere else. `BGSNG_TOKEN` in the environment overrides it for one run (CI, or a different account). bgsng never prints the token: dry runs and errors show `token ***`.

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
- **Dry run:** `--dry-run` prints the request with the token masked and sends nothing. It needs no token, and it skips name lookups, so a name stays in the printed URL.

## Safety

Destructive calls ask for confirmation at a terminal and need `--yes` otherwise. These are every `DELETE`, every `PUT` (it replaces the whole resource, such as a project's assignment rules or a SCIM user), a fixed list of operations such as data deletion requests and SCIM patches that can remove members, and error updates whose operation is `delete` or `discard`, whether that operation is in the body or the query string. Without a terminal and without `--yes`, bgsng exits 5 and sends nothing. `bgsng api` normalises its path (dropping empty segments; refusing `.` and `..` segments, encoded ones such as `%2e%2e` too, encoded slashes or backslashes, and spaces or control characters) and matches it against the spec, so a raw call is checked the same way; a raw call no template matches is still treated as destructive when it is a `DELETE` or `PUT` or its body asks to delete or discard. Path values such as `--error-id` may not be `.` or `..`.

Text from the API is shown with control and bidirectional characters escaped, so an error message cannot rewrite your terminal. bgsng never follows a redirect (it would replay the call, token included, somewhere nobody asked for); a 3xx is reported as an error. It stops reading a response past 64 MiB, and a `--body` from a file or stdin past 10 MiB; `--body @path` reads only regular files.

## Config

```sh
bgsng config set project storefront    # default for --project
bgsng config set org acme-corp  # default for --org
bgsng config set base-url URL      # e.g. a mock server; https, or http only to localhost
bgsng config get [KEY]
bgsng config unset KEY
```

The file is `~/.config/bgsng/config.toml`, or the path in `BGSNG_CONFIG`. It holds no secrets and rejects unknown keys. Because the token is sent to the base URL, every base URL (flag, `BGSNG_BASE_URL` or config) must be https; plain http is accepted only for localhost and loopback addresses. A base URL with a user name or password (`https://a@b`), spaces or control characters is refused, since it can read as one host and send to another. Precedence, highest first: flag, environment (`BGSNG_PROJECT`, `BGSNG_ORG`, `BGSNG_BASE_URL`), config file.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | OK |
| 1 | API error (4xx/5xx other than 401 and 429), `config get` of an unset key, or `self-update` refused a download (checksum, signature or team) |
| 2 | Usage: bad flag, missing value, unknown or ambiguous name |
| 3 | No token, or Bugsnag rejected it (401); also `auth status` and `doctor` when the token is missing or rejected |
| 4 | Still rate-limited after the retries |
| 5 | Destructive call not confirmed |
| 6 | Network failure, including `auth status` and `doctor` when Bugsnag cannot be reached |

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

- **One tool per command.** bgsng's own commands take their path (`bgsng auth login` is `auth_login`, `bgsng self-update` is `self_update`). An API operation takes its command name (`get-organization-collaborator-project-access-counts` is `get_organization_collaborator_project_access_counts`), or its group and command when another operation or tool has the same command name (`errors list` is `errors_list`). Flags and arguments become tool arguments, `--all`, `--limit`, `--per-page`, `--dry-run` and `--verbose` included. `ops` maps operation ids to commands.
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

## Releasing

1. Bump `version` in `Cargo.toml`, run `cargo update -p bgsng --offline`, then commit and push it like any change.
2. Run `/prepare-for-release` and continue only on its GO.
3. Run:

```sh
scripts/release.sh 0.2.0
```

`release.sh` makes no commits. Before changing anything it checks the version is plain `x.y.z` and matches `Cargo.toml`, that HEAD is a clean, pushed `main`, the tag is unused, the signing identity resolves, the `notary` notarytool keychain profile works and the `gh` account can see the repository. Then it runs fmt, clippy, the tests and `cargo deny`, builds an arm64 binary with the builder's folders remapped out of its embedded source paths, refuses it if `scripts/check-private.sh` still finds the builder's home path, username, git email or hostname in it, signs it with hardened runtime, notarizes it (uploaded inside a throwaway zip, since notarytool takes no bare binaries), confirms Apple's notarization record covers that exact binary, writes the checksum, and only then tags HEAD, pushes the tag, creates the GitHub release and installs the published build with `install.sh`. `BGSNG_NOTARY_PROFILE` picks a different notary profile.

What stays private: the signing certificate's private key and the notarization credentials live in the keychain (the `notary` profile) and are never read by these scripts, printed or committed; the certificate is chosen by hash, so no script names anyone. What a release does show is what every signed Mac binary shows: the certificate's holder name and Team ID inside the code signature. `git tag` makes a plain tag, which records no tagger.
