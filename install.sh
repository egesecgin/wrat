#!/bin/sh
# wrat installer, grabs the latest release binary for this platform, checks
# it against the release's SHA256SUMS, puts it on PATH, and runs the guided
# setup. Falls back to building from source with cargo when no prebuilt
# binary matches. A binary whose checksum does not match is never installed.
#
#   curl -fsSL https://raw.githubusercontent.com/egesecgin/wrat/main/install.sh | sh
#
# Afterwards `wrat update` keeps it current.
set -eu

REPO="${WRAT_REPO:-egesecgin/wrat}"   # set WRAT_REPO=you/wrat to override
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

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
  else shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

if [ -n "$target" ]; then
  base="https://github.com/$REPO/releases/latest/download"
  file="wrat-$target.tar.gz"
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  say "trying prebuilt binary: $base/$file"
  if curl -fsSL --proto '=https' --tlsv1.2 "$base/$file" -o "$tmp/$file" 2>/dev/null; then
    curl -fsSL --proto '=https' --tlsv1.2 "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" 2>/dev/null \
      || die "the release has no SHA256SUMS to check the download against"
    want=$(awk -v f="$file" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
    got=$(sha256_of "$tmp/$file")
    [ -n "$want" ] || die "SHA256SUMS does not list $file"
    [ "$want" = "$got" ] || die "checksum mismatch for $file: expected $want, got $got"
    say "checksum matches"
    mkdir "$tmp/x"
    tar -xzf "$tmp/$file" -C "$tmp/x" wrat
    [ -f "$tmp/x/wrat" ] && [ ! -L "$tmp/x/wrat" ] || die "the archive holds no wrat"
    chmod 755 "$tmp/x/wrat"
    mv -f "$tmp/x/wrat" "$BIN_DIR/wrat"
    rm -rf "$tmp"
    installed="binary"
  else
    say "no prebuilt binary for $target, will build from source"
  fi
fi

if [ -z "$installed" ]; then
  command -v cargo >/dev/null 2>&1 || die "cargo not found, install Rust from https://rustup.rs and re-run"
  if [ "$os" = "Linux" ]; then
    say "building needs ALSA headers (arch: alsa-lib · debian: libasound2-dev)"
  fi
  say "building wrat with cargo (a minute or two)…"
  if [ -f Cargo.toml ] && grep -q '^name = "wrat"' Cargo.toml; then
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

# ── optional: BlackHole for desktop audio on macOS ──────────────────────────
# wrat records system audio natively on macOS 14.2+ (a CoreAudio tap, nothing
# to install). BlackHole is only worth having on older macOS, or to route a
# single app's audio. It's a driver cask that needs your password, so it is
# offered, never forced: WRAT_BLACKHOLE=yes|no skips the question.
offer_blackhole() {
  [ "$os" = "Darwin" ] || return 0
  if [ -d /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver ]; then
    say "BlackHole already installed, desktop audio is covered"
    return 0
  fi
  ver=$(sw_vers -productVersion 2>/dev/null || echo 0)
  major=${ver%%.*}
  rest=${ver#*.}; minor=${rest%%.*}
  native=no
  if [ "$major" -gt 14 ] 2>/dev/null || { [ "$major" -eq 14 ] && [ "${minor:-0}" -ge 2 ]; } 2>/dev/null; then
    native=yes
  fi
  answer="${WRAT_BLACKHOLE:-}"
  if [ -z "$answer" ]; then
    if [ "$native" = yes ]; then
      say "desktop audio works natively on macOS $ver, no driver needed"
      prompt="install BlackHole anyway, for per-app routing? [y/N] "
      default=n
    else
      say "macOS $ver predates the native system-audio tap (14.2)"
      prompt="install BlackHole so wrat can record desktop audio? [Y/n] "
      default=y
    fi
    # `curl | sh` means stdin is this script, so ask the terminal directly.
    if [ -r /dev/tty ]; then
      printf '\033[38;5;215m▸\033[0m %s' "$prompt"
      read -r answer < /dev/tty || answer=""
    fi
    answer="${answer:-$default}"
  fi
  case "$answer" in
    y|Y|yes|YES) ;;
    *) return 0 ;;
  esac
  if ! command -v brew >/dev/null 2>&1; then
    say "no Homebrew; grab BlackHole from https://existential.audio/blackhole/"
    return 0
  fi
  say "installing BlackHole (macOS will ask for your password)…"
  brew install --cask blackhole-2ch || say "BlackHole install failed, wrat works without it"
}
offer_blackhole

say "starting guided setup…"
exec "$BIN_DIR/wrat" setup
