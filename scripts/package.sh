#!/usr/bin/env bash
# Release build for Apple Silicon: Developer ID signature with hardened runtime and
# timestamp, notarized, published as the signed binary itself (nothing to unpack on
# install). A bare CLI cannot be stapled, so Apple's record of it is checked online.
# The checksum is written last.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/signing.sh"
VERSION=${1:?usage: package.sh <version>}
NOTARY_PROFILE=${BGSNG_NOTARY_PROFILE:-notary}
cd "$ROOT"
IDENTITY="$(resolve_identity)"
xcrun notarytool history --keychain-profile "$NOTARY_PROFILE" >/dev/null 2>&1 \
  || die "notary keychain profile '$NOTARY_PROFILE' is missing or rejected; run: xcrun notarytool store-credentials $NOTARY_PROFILE"

use_private_paths "$ROOT"
cargo build --release --locked -p bgsng --target aarch64-apple-darwin
BIN=target/aarch64-apple-darwin/release/bgsng
# Nothing personal ships: no home path, username, git email or hostname.
scripts/check-private.sh "$BIN" >/dev/null
[ "$(lipo -archs "$BIN")" = "arm64" ] || die "expected an arm64 binary, got $(lipo -archs "$BIN")"
codesign --force --timestamp --options runtime --identifier dev.webteractive.bgsng --sign "$IDENTITY" "$BIN"
codesign --verify --strict "$BIN"

mkdir -p dist
OUT="dist/bgsng-$VERSION-macos-arm64"
rm -f "$OUT" "$OUT.sha256"
cp "$BIN" "$OUT"

# notarytool accepts only a zip, pkg or dmg, so the binary goes up inside a throwaway
# zip. Notarization is recorded against the binary's code hash, not the zip.
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
/usr/bin/zip -qj "$STAGE/notarize.zip" "$OUT"
# notarytool exits 0 on an Invalid verdict, so read the status from its JSON.
out="$(xcrun notarytool submit "$STAGE/notarize.zip" --keychain-profile "$NOTARY_PROFILE" --wait --output-format json)" \
  || die "notarytool submit failed"
status="$(printf '%s' "$out" | sed -n 's/.*"status" *: *"\([^"]*\)".*/\1/p')"
id="$(printf '%s' "$out" | sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p')"
if [ "$status" != "Accepted" ]; then
  xcrun notarytool log "$id" --keychain-profile "$NOTARY_PROFILE" >&2 || true
  die "notarization verdict: ${status:-unknown}"
fi
# Confirm Apple's record covers exactly the binary being published. The ticket can
# take a moment to be served after the verdict, so allow a few tries.
for try in 1 2 3 4 5 6; do
  codesign --verify --strict --check-notarization -R="notarized" "$OUT" 2>/dev/null && break
  [ "$try" = 6 ] && die "Apple has no notarization record for $OUT"
  sleep 10
done

shasum -a 256 "$OUT" | awk '{print $1}' > "$OUT.sha256"
echo "packaged $OUT"
