#!/bin/sh
# wrat installer — grabs the latest release binary for this platform, puts it
# on PATH, and runs the guided setup. Falls back to building from source with
# cargo when no prebuilt binary matches.
#
#   curl -fsSL https://raw.githubusercontent.com/OWNER/wrat/main/install.sh | sh
set -eu

REPO="${WRAT_REPO:-OWNER/wrat}"   # set WRAT_REPO=you/wrat to override
BIN_DIR="${WRAT_BIN_DIR:-$HOME/.local/bin}"

say() { printf '\033[38;5;215m▸\033[0m %s\n' "$1"; }
die() { printf '\033[31m✗ %s\033[0m\n' "$1" >&2; exit 1; }

os=$(uname -s)
arch=$(uname -m)
case "$os-$arch" in
  Darwin-arm64)  target="aarch64-apple-darwin" ;;
  Darwin-x86_64) target="x86_64-apple-darwin" ;;
  Linux-x86_64)  target="x86_64-unknown-linux-gnu" ;;
  Linux-aarch64) target="aarch64-unknown-linux-gnu" ;;
  *) target="" ;;
esac

mkdir -p "$BIN_DIR"
installed=""

if [ -n "$target" ] && [ "$REPO" != "OWNER/wrat" ]; then
  url="https://github.com/$REPO/releases/latest/download/wrat-$target.tar.gz"
  say "trying prebuilt binary: $url"
  if curl -fsSL "$url" -o /tmp/wrat.tar.gz 2>/dev/null; then
    tar -xzf /tmp/wrat.tar.gz -C "$BIN_DIR" wrat
    chmod +x "$BIN_DIR/wrat"
    rm -f /tmp/wrat.tar.gz
    installed="binary"
  else
    say "no prebuilt binary for $target — will build from source"
  fi
fi

if [ -z "$installed" ]; then
  command -v cargo >/dev/null 2>&1 || die "cargo not found — install Rust from https://rustup.rs and re-run"
  if [ "$os" = "Linux" ]; then
    say "building needs ALSA headers (arch: alsa-lib · debian: libasound2-dev)"
  fi
  say "building wrat with cargo (a minute or two)…"
  if [ "$REPO" = "OWNER/wrat" ] && [ -f Cargo.toml ]; then
    cargo install --path . --root "${BIN_DIR%/bin}" --quiet
  else
    cargo install --git "https://github.com/$REPO" --root "${BIN_DIR%/bin}" --quiet
  fi
  installed="source"
fi

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) say "add $BIN_DIR to your PATH (e.g. export PATH=\"$BIN_DIR:\$PATH\")" ;;
esac

say "installed ($installed) → $BIN_DIR/wrat"
say "starting guided setup…"
exec "$BIN_DIR/wrat" setup
