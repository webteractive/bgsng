#!/usr/bin/env bash
# Sourced by build-dev.sh, package.sh and release.sh; not run on its own.
# Finds the single Developer ID Application identity by SHA-1 hash, so the source
# never names anyone (macos-release-signing rule).
die() { echo "$(basename "$0"): $*" >&2; exit 1; }
resolve_identity() {
  if [ -n "${BGSNG_SIGN_IDENTITY:-}" ]; then
    security find-identity -v -p codesigning | grep -qF "$BGSNG_SIGN_IDENTITY" \
      || die "BGSNG_SIGN_IDENTITY is not a valid signing identity in the keychain"
    printf '%s' "$BGSNG_SIGN_IDENTITY"; return
  fi
  local found
  found=$(security find-identity -v -p codesigning | grep '"Developer ID Application: ' || true)
  case $(printf '%s' "$found" | grep -c . || true) in
    0) die "no Developer ID Application certificate; pass --adhoc to build unsigned (the Keychain will prompt)" ;;
    1) printf '%s' "$found" | awk '{print $2}' ;;
    *) die "several Developer ID Application certificates; pick one with BGSNG_SIGN_IDENTITY=<hash>" ;;
  esac
}

# Rust embeds source paths for panic messages, so a plain build names its builder's
# home folder and username hundreds of times. Map the folders paths come from to
# neutral names; the general home mapping goes first so the specific ones win.
# CARGO_ENCODED_RUSTFLAGS (0x1f-separated) survives paths with spaces.
use_private_paths() {
  local root=$1 sep=$'\x1f'
  export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~${sep}--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo${sep}--remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=rustup${sep}--remap-path-prefix=$root=bgsng"
}
