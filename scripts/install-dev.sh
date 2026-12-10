#!/usr/bin/env bash
# Copies the signed dev build into ~/.local/bin and prints its version.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
[ -x "$ROOT/dist/bgsng" ] || { echo "install-dev: run scripts/build-dev.sh first" >&2; exit 1; }
mkdir -p "$HOME/.local/bin"
cp "$ROOT/dist/bgsng" "$HOME/.local/bin/bgsng.new"
mv "$HOME/.local/bin/bgsng.new" "$HOME/.local/bin/bgsng"
"$HOME/.local/bin/bgsng" --version
