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
