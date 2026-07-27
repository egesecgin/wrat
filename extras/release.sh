#!/bin/sh
# Fill the tap formula with real sha256s for a tagged release.
#
#   extras/release.sh v0.1.0 yourgithubname
#
# Downloads the release tarballs the GitHub workflow built, computes their
# sha256s, and writes a ready-to-commit Formula/wrat.rb next to this script.
# Commit that file to github.com/<owner>/homebrew-tap and you're live:
#   brew install <owner>/tap/wrat
set -eu

TAG="${1:?usage: release.sh <tag> <github-owner>}"
OWNER="${2:?usage: release.sh <tag> <github-owner>}"
VERSION="${TAG#v}"
BASE="https://github.com/$OWNER/wrat/releases/download/$TAG"
DIR="$(mktemp -d)"
HERE="$(cd "$(dirname "$0")" && pwd)"

sha_for() {
  curl -fsSL "$BASE/wrat-$1.tar.gz" -o "$DIR/$1.tar.gz"
  shasum -a 256 "$DIR/$1.tar.gz" | cut -d' ' -f1
}

echo "fetching release assets for $TAG..."
SHA_ARM64=$(sha_for aarch64-apple-darwin)
SHA_X86_64=$(sha_for x86_64-apple-darwin)
SHA_LINUX=$(sha_for x86_64-unknown-linux-gnu)

sed -e "s/OWNER/$OWNER/g" \
    -e "s/version \"[^\"]*\"/version \"$VERSION\"/" \
    -e "s/SHA_ARM64/$SHA_ARM64/" \
    -e "s/SHA_X86_64/$SHA_X86_64/" \
    -e "s/SHA_LINUX/$SHA_LINUX/" \
    "$HERE/homebrew-formula.rb" > "$HERE/wrat.rb"

rm -rf "$DIR"
echo "wrote $HERE/wrat.rb"
echo "next: commit it as Formula/wrat.rb in github.com/$OWNER/homebrew-tap"
echo "then: brew install $OWNER/tap/wrat"
