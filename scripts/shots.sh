#!/bin/sh
# The README's images: every screen drawn from invented data by the shots
# example, then put together by scripts/collage.py.
#
#   scripts/shots.sh            all of it, into docs/ (about a minute)
#   SHOTS=/some/dir scripts/shots.sh   keep the single screens somewhere else
#
# Writes docs/hero.png, docs/themes.png, docs/tour.png, docs/recording.gif.
# The single screens (SVG, framed SVG, 2x PNG) stay in target/shots, which
# git ignores. Needs rsvg-convert (brew install librsvg) and Pillow
# (pip install pillow). Nothing reads your settings, history or microphone:
# the example runs with HOME in a throwaway folder.
set -eu
cd "$(dirname "$0")/.."
command -v rsvg-convert >/dev/null || { echo "shots.sh: rsvg-convert not found (brew install librsvg)" >&2; exit 1; }
python3 -c 'import PIL' 2>/dev/null || { echo "shots.sh: Pillow not found (pip install pillow)" >&2; exit 1; }

shots=${SHOTS:-target/shots}
rm -rf "$shots"
cargo run -q -p wrat --release --example shots -- "$shots" --frames spectrum:waterfall:90 >/dev/null
python3 scripts/collage.py "$shots" docs
