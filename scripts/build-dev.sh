#!/usr/bin/env bash
# Builds the dev binary into dist/bgsng. No code signing: the linker's ad-hoc
# signature is all Apple Silicon needs to run it, and bgsng keeps no Keychain item
# that would care who signed it.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/build-env.sh"
cd "$ROOT"
use_private_paths "$ROOT"
cargo build --release --locked -p bgsng
mkdir -p dist
cp target/release/bgsng dist/bgsng
echo "built dist/bgsng"
