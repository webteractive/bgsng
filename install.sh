#!/usr/bin/env bash
# Installs the latest published bgsng release into ~/.local/bin. The repository is
# private, so the download goes through the gh CLI and its login.
# BGSNG_TEAM_ID=<Apple team ID> pins who may sign it on a first install.
set -euo pipefail
REPO=webteractive/bgsng
die() { echo "install: $*" >&2; exit 1; }
[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || die "bgsng ships for macOS on Apple Silicon only"
command -v gh >/dev/null || die "needs the gh CLI (brew install gh, then gh auth login)"
TAG="$(gh release view --repo "$REPO" --json tagName -q .tagName)" || die "no release found in $REPO (is gh logged in to an account that can see it?)"
VERSION=${TAG#v}
# The tag becomes part of a path and a download pattern, so only x.y.z gets through.
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "the latest release tag is not a version: $TAG"
# The release assets are the signed binary itself and its checksum: nothing to unpack.
ASSET="bgsng-$VERSION-macos-arm64"
# Who may sign the download is settled before anything is fetched: BGSNG_TEAM_ID when
# set, else the team of the bgsng already installed. With neither, the person at the
# terminal confirms the signer after verification; a script cannot, so it is refused.
TEAM="${BGSNG_TEAM_ID:-}"
if [ -n "$TEAM" ]; then
  [[ "$TEAM" =~ ^[A-Za-z0-9]{1,20}$ ]] || die "BGSNG_TEAM_ID must be letters and digits only"
elif [ -x "$HOME/.local/bin/bgsng" ]; then
  TEAM="$(/usr/bin/codesign -dv "$HOME/.local/bin/bgsng" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
  [ "$TEAM" = "not set" ] && TEAM=""
  [ -z "$TEAM" ] || [[ "$TEAM" =~ ^[A-Za-z0-9]{1,20}$ ]] || die "unexpected team identifier on the installed bgsng"
fi
if [ -z "$TEAM" ] && [ ! -t 0 ]; then
  die "nothing pins who may sign bgsng here; set BGSNG_TEAM_ID=<the publisher's Apple team ID>, or run this in a terminal to confirm the signer"
fi
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
gh release download "$TAG" --repo "$REPO" -p "$ASSET" -p "$ASSET.sha256" -D "$TMP"
NEW="$TMP/$ASSET"
[ -f "$NEW" ] && [ ! -L "$NEW" ] || die "the release did not download $ASSET as a plain file"
# System tools by absolute path, so a planted copy earlier on PATH cannot vouch for
# the download. gh comes from PATH, so nothing it returns is trusted until codesign
# has checked it.
[ "$(/usr/bin/shasum -a 256 "$NEW" | awk '{print $1}')" = "$(tr -d '[:space:]' < "$NEW.sha256")" ] \
  || die "checksum mismatch"
# The checksum comes from the same release as the binary, so it proves only that the
# download is whole. The signature proves who built it: an intact Developer ID
# signature, from the pinned team when there is one, checked by codesign itself.
REQUIREMENT='anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists'
# The identifier as well: the same team signs other tools, and any of them published
# as a bgsng release would otherwise pass.
REQUIREMENT="$REQUIREMENT and identifier \"dev.webteractive.bgsng\""
[ -z "$TEAM" ] || REQUIREMENT="$REQUIREMENT and certificate leaf[subject.OU] = \"$TEAM\""
/usr/bin/codesign --verify --strict -R="$REQUIREMENT" "$NEW" 2>/dev/null \
  || die "the downloaded binary is not bgsng Developer ID signed${TEAM:+ by team $TEAM}, or its signature is broken"
if [ -z "$TEAM" ]; then
  INFO="$(/usr/bin/codesign -dv --verbose=2 "$NEW" 2>&1)"
  SIGNER="$(printf '%s\n' "$INFO" | sed -n 's/^Authority=//p' | head -1)"
  SIGNED_TEAM="$(printf '%s\n' "$INFO" | sed -n 's/^TeamIdentifier=//p')"
  printf 'bgsng %s is signed by "%s" (team %s).\nInstall it only if that is who publishes bgsng. Install? [y/N] ' \
    "$VERSION" "$SIGNER" "$SIGNED_TEAM" >&2
  read -r answer || answer=""
  case "$answer" in y|Y|yes|YES) ;; *) die "not installed" ;; esac
fi
# The signature says who built it, not which version: an older signed bgsng published
# under a newer tag would roll back. It runs only once its signer is pinned or confirmed.
chmod 755 "$NEW"
REPORTED="$("$NEW" --version 2>/dev/null | awk 'NR==1 && $1=="bgsng" {print $2}')" || REPORTED=""
[ "$REPORTED" = "$VERSION" ] || die "the $TAG download reports version '${REPORTED}', not $VERSION"
mkdir -p "$HOME/.local/bin"
# Through a temporary name, so a running bgsng is never overwritten in place.
rm -f "$HOME/.local/bin/bgsng.new"
mv "$NEW" "$HOME/.local/bin/bgsng.new"
mv "$HOME/.local/bin/bgsng.new" "$HOME/.local/bin/bgsng"
"$HOME/.local/bin/bgsng" --version
