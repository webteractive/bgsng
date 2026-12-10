#!/usr/bin/env bash
# Re-downloads the official Bugsnag Data Access API spec into spec/data-access-api.json.
# Review the diff like code before committing: it changes the command tree.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
URL="https://api.swaggerhub.com/apis/smartbear-public/bugsnag-data-access-api/2/swagger.json"
TMP="$(mktemp)"
trap 'rm -f "$TMP"' EXIT
curl -fsSL "$URL" | jq . > "$TMP"
mv "$TMP" "$ROOT/spec/data-access-api.json"
trap - EXIT
jq '[.paths[] | to_entries[] | select(.key | test("^(get|post|put|patch|delete)$"))] | length' \
  "$ROOT/spec/data-access-api.json" | xargs printf 'operations: %s\n'
