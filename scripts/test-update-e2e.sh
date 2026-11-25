#!/bin/sh
# `wrat update`, end to end, with nothing published: a local server plays
# GitHub, serving a feed and an archive with a newer "wrat" in it, and the
# debug build, copied into a scratch folder, must
#
#   1. replace itself with it (the copy then answers as the new version);
#   2. refuse an archive whose checksum does not match the feed.
#
#   cargo build -p wrat && scripts/test-update-e2e.sh [scratch folder]
#
# Runs with a scratch HOME. Only debug builds accept the local server
# (WRAT_UPDATE_ORIGIN).
set -eu
cd "$(dirname "$0")/.."
ROOT=$(pwd)
WORK=${1:-$(mktemp -d)}
mkdir -p "$WORK"
WORK=$(cd "$WORK" && pwd)
BIN=$ROOT/target/debug/wrat
[ -x "$BIN" ] || { echo "build first: cargo build -p wrat"; exit 1; }
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) KEY=macos-aarch64 TARGET=aarch64-apple-darwin ;;
  Darwin-x86_64) KEY=macos-x86_64 TARGET=x86_64-apple-darwin ;;
  *) KEY=linux-x86_64 TARGET=x86_64-unknown-linux-gnu ;;
esac
PORT=${PORT:-18766}
ORIGIN=http://127.0.0.1:$PORT
SERVE=$WORK/server
DL=$SERVE/egesecgin/wrat/releases/download/v9.9.9
FEED=$SERVE/egesecgin/wrat/releases/latest/download/latest.json
EXE=$WORK/bin/wrat

publish() {
  rm -rf "$SERVE/egesecgin" "$WORK/pkg"
  mkdir -p "$DL" "$(dirname "$FEED")" "$WORK/pkg"
  # The "new version": a stand-in that says it is 9.9.9.
  printf '#!/bin/sh\necho "wrat 9.9.9"\n' > "$WORK/pkg/wrat"
  chmod 755 "$WORK/pkg/wrat"
  tar -czf "$DL/wrat-$TARGET.tar.gz" -C "$WORK/pkg" wrat
  python3 "$ROOT/scripts/make-feed.py" --repo wrat --version 9.9.9 --base "$ORIGIN" \
    --asset "$KEY=$DL/wrat-$TARGET.tar.gz" > "$FEED"
  if [ "${1:-}" = bad ]; then
    sed -i.bak 's/"sha256": "[0-9a-f]*"/"sha256": "1111111111111111111111111111111111111111111111111111111111111111"/' "$FEED"
  fi
}

install_copy() {
  rm -rf "$WORK/bin" "$WORK/home"
  mkdir -p "$WORK/bin" "$WORK/home"
  cp "$BIN" "$EXE"
  chmod 755 "$EXE"
}

run_update() { HOME=$WORK/home WRAT_UPDATE_ORIGIN=$ORIGIN "$EXE" update; }

mkdir -p "$SERVE"
python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$SERVE" >/dev/null 2>&1 &
SERVER=$!
trap 'kill $SERVER 2>/dev/null; rm -rf "$WORK/bin" "$WORK/pkg" "$SERVE" "$WORK/home"' EXIT
sleep 1
fail=0

echo "== 1. a newer version: installed in place"
install_copy
publish
if run_update && [ "$("$EXE" --version)" = "wrat 9.9.9" ] && [ -x "$EXE" ]; then
  echo "ok: $("$EXE" --version), mode $(ls -l "$EXE" | cut -c1-10)"
else
  echo "FAILED"; fail=1
fi
ls -a "$WORK/bin"

echo "== 2. a checksum that does not match: refused"
install_copy
publish bad
if run_update; then echo "FAILED: installed"; fail=1; fi
cmp -s "$BIN" "$EXE" && echo "ok: unchanged" || { echo "FAILED: changed"; fail=1; }

[ $fail = 0 ] && echo "all passed" || echo "some failed"
exit $fail
