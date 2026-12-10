#!/usr/bin/env bash
# Builds a Developer ID-signed dev binary so the Keychain sees the same identity on
# every rebuild and keeps trusting it. --adhoc skips signing for a machine without
# the certificate; the Keychain then prompts after each build, and the output is not
# for shipping.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/signing.sh"
ADHOC=0
[ "${1:-}" = "--adhoc" ] && ADHOC=1
cd "$ROOT"
use_private_paths "$ROOT"
cargo build --release --locked -p bgsng
mkdir -p dist
cp target/release/bgsng dist/bgsng
if [ "$ADHOC" = 1 ]; then
  codesign --force --sign - dist/bgsng
  echo "built dist/bgsng (AD-HOC: not for shipping; the Keychain will prompt after each rebuild)"
else
  IDENTITY="$(resolve_identity)"
  codesign --force --timestamp --options runtime --identifier dev.webteractive.bgsng --sign "$IDENTITY" dist/bgsng
  codesign --verify --strict dist/bgsng
  echo "built dist/bgsng (signed)"
fi
