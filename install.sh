#!/usr/bin/env bash
# Installs the latest published bgsng release into ~/.local/bin, through the gh CLI.
# Nothing gh returns is trusted until it passes three checks: the checksum (the
# download is whole), a signature from the bgsng release key below (who built it),
# and the version the binary reports (it is the tagged release). Releases carry no
# Apple code signature.
set -euo pipefail
REPO=webteractive/bgsng
# The public half of the release-signing key; bgsng self-update carries the same.
RELEASE_KEY="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC5DgLWfu3BhbVDmJXH3VLF4jF4RzieORH5gK4ZNfn3k"
die() { echo "install: $*" >&2; exit 1; }
[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || die "bgsng ships for macOS on Apple Silicon only"
command -v gh >/dev/null || die "needs the gh CLI (brew install gh, then gh auth login)"
TAG="$(gh release view --repo "$REPO" --json tagName -q .tagName)" || die "no release found in $REPO"
VERSION=${TAG#v}
# The tag becomes part of a path and a download pattern, so only x.y.z gets through.
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "the latest release tag is not a version: $TAG"
# The release assets are the binary, its checksum and its signature: nothing to unpack.
ASSET="bgsng-$VERSION-macos-arm64"
TMP="$(mktemp -d)"
# The trust file lives apart from the download, so nothing gh writes can stand in for it.
TRUST="$(mktemp -d)"
trap 'rm -rf "$TMP" "$TRUST"' EXIT
gh release download "$TAG" --repo "$REPO" -p "$ASSET" -p "$ASSET.sha256" -p "$ASSET.sig" -D "$TMP"
NEW="$TMP/$ASSET"
[ -f "$NEW" ] && [ ! -L "$NEW" ] || die "the release did not download $ASSET as a plain file"
# shasum by absolute path, so a planted copy earlier on PATH cannot vouch for the download.
[ "$(/usr/bin/shasum -a 256 "$NEW" | awk '{print $1}')" = "$(tr -d '[:space:]' < "$NEW.sha256")" ] \
  || die "checksum mismatch"
# The checksum comes from the same release, so it proves only that the download is
# whole. The signature ties it to the release key, and is checked before it runs.
printf 'bgsng-release namespaces="bgsng-release" %s\n' "$RELEASE_KEY" > "$TRUST/allowed_signers"
/usr/bin/ssh-keygen -Y verify -f "$TRUST/allowed_signers" -I bgsng-release -n bgsng-release \
  -s "$NEW.sig" < "$NEW" >/dev/null 2>&1 \
  || die "$ASSET is not signed by the bgsng release key"
# The version it reports must be the tag's: an older bgsng published under a newer
# tag would roll back.
chmod 755 "$NEW"
REPORTED="$("$NEW" --version 2>/dev/null | awk 'NR==1 && $1=="bgsng" {print $2}')" || REPORTED=""
[ "$REPORTED" = "$VERSION" ] || die "the $TAG download reports version '${REPORTED}', not $VERSION"
mkdir -p "$HOME/.local/bin"
# Through a temporary name, so a running bgsng is never overwritten in place.
rm -f "$HOME/.local/bin/bgsng.new"
mv "$NEW" "$HOME/.local/bin/bgsng.new"
mv "$HOME/.local/bin/bgsng.new" "$HOME/.local/bin/bgsng"
"$HOME/.local/bin/bgsng" --version
