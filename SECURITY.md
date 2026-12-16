# Security

bgsng handles a Bugsnag personal auth token and, through `bgsng mcp`, takes calls
from AI agents, so reports about either are especially welcome.

## Reporting a vulnerability

Report it privately through this repository's Security tab ("Report a
vulnerability"). Please do not open a public issue, and do not include a real
token in the report.

## What bgsng aims to guarantee

- The token is never printed, logged or returned by an MCP tool. It is stored
  encrypted in `~/.config/bgsng/credentials`, with its key in
  `~/.config/bgsng/key`; both are 0600. A program running as you that can read
  both files can read the token: that is outside what bgsng can prevent.
- The token is sent only to the configured base URL, which must be https
  (plain http only to localhost), and never across a redirect.
- `install.sh` and `bgsng self-update` run or install a downloaded release only
  once its signature verifies against the release key built into them. An
  installed bgsng therefore cannot be updated to a binary by someone who only has
  access to the repository. A first install is different: it runs `install.sh`
  from `main`, key included, so it trusts whoever can push there.
- Destructive calls are confirmed first: at a terminal, with `--yes`, or through
  the MCP client's own prompt. An MCP caller cannot change where the token goes
  without your answer.

A way around any of these is a vulnerability.
