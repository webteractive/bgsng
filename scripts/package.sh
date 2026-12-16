#!/usr/bin/env bash
# Release build for Apple Silicon, published as the binary itself (nothing to unpack
# on install) with its checksum and an ssh-keygen signature from the release key file
# (BGSNG_RELEASE_KEY_FILE). No Apple code signing or notarization: install.sh and
# self-update download it themselves, which does not quarantine the file, and verify the
# signature against the public key they carry.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/build-env.sh"
VERSION=${1:?usage: package.sh <version>}
cd "$ROOT"
use_private_paths "$ROOT"
check_release_key "$ROOT"
cargo build --release --locked -p bgsng --target aarch64-apple-darwin
BIN=target/aarch64-apple-darwin/release/bgsng
# Nothing personal ships: no home path, username, git email or hostname.
scripts/check-private.sh "$BIN" >/dev/null
[ "$(lipo -archs "$BIN")" = "arm64" ] || die "expected an arm64 binary, got $(lipo -archs "$BIN")"
mkdir -p dist
OUT="dist/bgsng-$VERSION-macos-arm64"
rm -f "$OUT" "$OUT.sha256" "$OUT.sig"
cp "$BIN" "$OUT"
shasum -a 256 "$OUT" | awk '{print $1}' > "$OUT.sha256"
/usr/bin/ssh-keygen -Y sign -q -f "$RELEASE_KEY_FILE" -n "$RELEASE_NAMESPACE" "$OUT"
verify_release_signature "$ROOT" "$OUT"
echo "packaged $OUT"
