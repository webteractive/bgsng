#!/usr/bin/env bash
# Refuses a build that carries the builder's personal details: their home path,
# username, git email or hostname. Rust embeds source paths for panic messages, so
# without --remap-path-prefix a release binary names its builder's home folder.
# Prints which kind was found, never the value, so the output is safe to share.
set -euo pipefail
FILE=${1:?usage: check-private.sh <file>}
[ -f "$FILE" ] || { echo "check-private: no such file: $FILE" >&2; exit 2; }

found=0
check() { # kind literal
  local kind=$1 literal=$2
  # Too short to mean anything, and would match by accident.
  [ "${#literal}" -ge 4 ] || return 0
  if LC_ALL=C grep -a -q -F -- "$literal" "$FILE"; then
    echo "check-private: $FILE contains the builder's $kind" >&2
    found=1
  fi
}

check "home path" "$HOME"
check "username" "${USER:-$(id -un)}"
check "git email" "$(git config --global user.email 2>/dev/null || true)"
check "hostname" "$(hostname -s 2>/dev/null || true)"
check "hostname" "$(scutil --get LocalHostName 2>/dev/null || true)"
check "hostname" "$(scutil --get ComputerName 2>/dev/null || true)"

[ "$found" = 0 ] || exit 1
echo "check-private: $FILE carries no home path, username, git email or hostname"
