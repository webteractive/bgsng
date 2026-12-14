#!/usr/bin/env bash
# Release build for Apple Silicon, published as the binary itself (nothing to unpack
# on install) with its checksum, written last. Not code-signed or notarized: install.sh
# and self-update download through gh, which does not quarantine the file.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/build-env.sh"
VERSION=${1:?usage: package.sh <version>}
cd "$ROOT"
use_private_paths "$ROOT"
cargo build --release --locked -p bgsng --target aarch64-apple-darwin
BIN=target/aarch64-apple-darwin/release/bgsng
# Nothing personal ships: no home path, username, git email or hostname.
scripts/check-private.sh "$BIN" >/dev/null
[ "$(lipo -archs "$BIN")" = "arm64" ] || die "expected an arm64 binary, got $(lipo -archs "$BIN")"
mkdir -p dist
OUT="dist/bgsng-$VERSION-macos-arm64"
rm -f "$OUT" "$OUT.sha256"
cp "$BIN" "$OUT"
shasum -a 256 "$OUT" | awk '{print $1}' > "$OUT.sha256"
echo "packaged $OUT"
