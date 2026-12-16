#!/usr/bin/env bash
# Releases bgsng: checks, tag, arm64 binary with its checksum and signature on a
# GitHub release, then installs the published build.
#
# It makes no commits. Bump the version in Cargo.toml, commit and push that like any
# change (so the push gates and reviews see it), and get a GO from /prepare-for-release
# for the range first (releases rule). This script then only tags the pushed HEAD, so
# its one push publishes a tag and no new commits. Everything is checked before the
# tag, so a failure leaves nothing behind.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO=webteractive/bgsng
VERSION=${1:?usage: release.sh <version>, e.g. 0.1.0}
cd "$ROOT"
. scripts/build-env.sh

# install.sh and self-update accept only x.y.z tags.
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version must look like 1.2.3, got $VERSION"
# The signing key must be the one install.sh and self-update trust, or every install
# of this release would be refused.
check_release_key "$ROOT"
[ "$(git rev-parse --abbrev-ref HEAD)" = main ] || die "release from main"
git diff --quiet && git diff --cached --quiet || die "the working tree is not clean"
[ -z "$(git tag -l "v$VERSION")" ] || die "tag v$VERSION already exists"
CURRENT="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
[ "$CURRENT" = "$VERSION" ] || die "Cargo.toml says $CURRENT; bump it to $VERSION (and cargo update -p bgsng --offline), commit and push first"
git fetch --quiet origin main
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || die "HEAD is not origin/main; push the release commit first"
# gh has one active account; show which one will publish before anything changes.
ACCOUNT="$(gh api user --jq .login)" || die "gh is not authenticated"
gh repo view "$REPO" >/dev/null 2>&1 || die "gh account $ACCOUNT cannot see $REPO; switch with gh auth switch"
# install.sh and self-update download without a login, so nobody could install a
# release of a private repository, this script's last step included.
[ "$(gh repo view "$REPO" --json visibility -q .visibility)" = PUBLIC ] || die "$REPO is not public, so install.sh could not download the release; make it public first"
echo "releasing bgsng $VERSION as gh account $ACCOUNT"

cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
# Package before tagging, so a failed build leaves no tag behind.
BGSNG_GIT_SHA="$(git rev-parse --short HEAD)" BGSNG_BUILD_DATE="$(date -u +%Y-%m-%d)" \
  scripts/package.sh "$VERSION"
git tag "v$VERSION"
git push origin "v$VERSION"
OUT="dist/bgsng-$VERSION-macos-arm64"
gh release create "v$VERSION" "$OUT" "$OUT.sha256" "$OUT.sig" \
  --repo "$REPO" --title "bgsng $VERSION" --notes "bgsng $VERSION for macOS on Apple Silicon. Install with install.sh or bgsng self-update, which check the .sha256 checksum and the .sig signature (ssh-keygen, namespace bgsng-release) against the release key they carry."

# Install the published artifact, not the local build, then clear release output
# (releases rule).
./install.sh
rm -rf dist target/aarch64-apple-darwin/release
echo "released and installed v$VERSION"
