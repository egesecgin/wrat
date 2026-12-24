#!/bin/sh
# The README's images: windows drawn from invented data by the shots example,
# then put together by scripts/collage.py.
#
#   scripts/shots.sh            all of it, into docs/ (a few minutes)
#   SHOTS=/some/dir scripts/shots.sh   keep the single windows somewhere else
#
# Writes hero.png, recording.gif, meeting.png, history.png and themes.png. The
# single windows (SVG, framed SVG, 2x PNG) stay in target/shots, which git
# ignores. Needs rsvg-convert (brew install librsvg) and Pillow
# (pip install pillow). Nothing reads your settings, history or microphone:
# the example runs with HOME in a throwaway folder.
#
# Every screen of the app, for looking at: cargo run -p wrat --release
# --example shots -- <dir>
set -eu
cd "$(dirname "$0")/.."
command -v rsvg-convert >/dev/null || { echo "shots.sh: rsvg-convert not found (brew install librsvg)" >&2; exit 1; }
python3 -c 'import PIL' 2>/dev/null || { echo "shots.sh: Pillow not found (pip install pillow)" >&2; exit 1; }

shots=${SHOTS:-target/shots}
rm -rf "$shots"
cargo run -q -p wrat --release --example shots -- "$shots" --only readme-,wall- --take 3 >/dev/null
python3 scripts/collage.py "$shots" docs
