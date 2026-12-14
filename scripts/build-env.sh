#!/usr/bin/env bash
# Sourced by build-dev.sh, package.sh and release.sh; not run on its own.
die() { echo "$(basename "$0"): $*" >&2; exit 1; }

# Rust embeds source paths for panic messages, so a plain build names its builder's
# home folder and username hundreds of times. Map the folders paths come from to
# neutral names; the general home mapping goes first so the specific ones win.
# CARGO_ENCODED_RUSTFLAGS (0x1f-separated) survives paths with spaces.
use_private_paths() {
  local root=$1 sep=$'\x1f'
  export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~${sep}--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo${sep}--remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=rustup${sep}--remap-path-prefix=$root=bgsng"
}

# The release-signing key: an ed25519 file outside the repository, never committed.
RELEASE_KEY_FILE="${BGSNG_RELEASE_KEY_FILE:-$HOME/.config/bgsng-release/release-ed25519}"
RELEASE_NAMESPACE=bgsng-release

# Refuses a missing key, or one whose public half is not the RELEASE_KEY that
# install.sh (and self-update) trust, before anything is built or tagged.
check_release_key() {
  local root=$1 trusted actual
  [ -f "$RELEASE_KEY_FILE" ] || die "no release key at $RELEASE_KEY_FILE (set BGSNG_RELEASE_KEY_FILE)"
  trusted="$(sed -n 's/^RELEASE_KEY="\(.*\)"$/\1/p' "$root/install.sh")"
  actual="$(/usr/bin/ssh-keygen -y -f "$RELEASE_KEY_FILE" </dev/null 2>/dev/null | cut -d' ' -f1,2)" || actual=""
  [ -n "$trusted" ] && [ "$actual" = "$trusted" ] \
    || die "the key at $RELEASE_KEY_FILE is not the release key install.sh trusts"
}

# Checks $1.sig the way install.sh and self-update will.
verify_release_signature() {
  local root=$1 file=$2 signers
  signers="$(mktemp)"
  printf '%s namespaces="%s" %s\n' "$RELEASE_NAMESPACE" "$RELEASE_NAMESPACE" \
    "$(sed -n 's/^RELEASE_KEY="\(.*\)"$/\1/p' "$root/install.sh")" > "$signers"
  /usr/bin/ssh-keygen -Y verify -f "$signers" -I "$RELEASE_NAMESPACE" -n "$RELEASE_NAMESPACE" \
    -s "$file.sig" < "$file" >/dev/null 2>&1 || { rm -f "$signers"; die "$file.sig does not verify"; }
  rm -f "$signers"
}
