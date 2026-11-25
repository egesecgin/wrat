#!/bin/sh
# Cut a release: bump the version, date the changelog, commit and tag.
#
#   scripts/release.sh 0.3.0          everything local; nothing leaves this machine
#   scripts/release.sh 0.3.0 --push   then push the commit and the tag, which
#                                     starts the release workflow (a draft)
#
# The version lives in one place, [workspace.package] in Cargo.toml; the
# crates inherit it and the release workflow refuses a tag that disagrees.
set -eu
cd "$(dirname "$0")/.."

die() { printf 'release: %s\n' "$1" >&2; exit 1; }

version=${1:-}
push=no
[ "${2:-}" = "--push" ] && push=yes
echo "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$' || die "usage: scripts/release.sh <version> [--push], e.g. 0.3.0"
tag="v$version"

[ -z "$(git status --porcelain --untracked-files=no)" ] || die "commit or set aside your changes first"
git rev-parse -q --verify "refs/tags/$tag" >/dev/null && die "$tag already exists"
grep -q '^## Unreleased' CHANGELOG.md || die "CHANGELOG.md has no '## Unreleased' section to release"

# The workspace version (the first version = line, under [workspace.package]).
current=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sed -i.bak "s/^version = \"$current\"/version = \"$version\"/" Cargo.toml && rm -f Cargo.toml.bak
# The lock file names the crates' own version too.
cargo update --workspace --offline >/dev/null 2>&1 || cargo update --workspace >/dev/null

today=$(date -u +%Y-%m-%d)
sed -i.bak "s/^## Unreleased.*/## Unreleased\\
\\
## $version - $today/" CHANGELOG.md && rm -f CHANGELOG.md.bak

git add Cargo.toml Cargo.lock CHANGELOG.md
git commit -q -m "release $version"
git tag -a "$tag" -m "wrat $version"
echo "tagged $tag ($current -> $version)"

if [ "$push" = yes ]; then
  git push origin HEAD "$tag"
  echo "pushed: the release workflow builds a draft release for $tag"
else
  echo "nothing pushed. When ready: git push origin HEAD $tag"
fi
