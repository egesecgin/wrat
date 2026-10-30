# Homebrew formula for a PERSONAL TAP (binary bottles from GitHub releases).
# This is the fast route, no review, works today:
#
#   1. push wrat to github.com/OWNER/wrat and tag a release:
#        git tag v0.1.0 && git push --tags
#      (.github/workflows/release.yaml builds the tarballs automatically)
#   2. create a repo called github.com/OWNER/homebrew-tap
#   3. run extras/release.sh v0.1.0 OWNER, it downloads the release
#      tarballs, fills in the sha256 fields below, and prints the finished
#      formula; commit it to the tap as Formula/wrat.rb
#   4. anyone can then: brew install OWNER/tap/wrat
#
# For the OFFICIAL homebrew-core route, see extras/homebrew-core-formula.rb.
class Wrat < Formula
  desc "Voice to clipboard in one keystroke - terminal whisper recorder"
  homepage "https://github.com/OWNER/wrat"
  version "0.1.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/OWNER/wrat/releases/download/v#{version}/wrat-aarch64-apple-darwin.tar.gz"
      sha256 "SHA_ARM64"
    end
    on_intel do
      url "https://github.com/OWNER/wrat/releases/download/v#{version}/wrat-x86_64-apple-darwin.tar.gz"
      sha256 "SHA_X86_64"
    end
  end

  on_linux do
    url "https://github.com/OWNER/wrat/releases/download/v#{version}/wrat-x86_64-unknown-linux-gnu.tar.gz"
    sha256 "SHA_LINUX"
  end

  def install
    bin.install "wrat"
  end

  # `brew services start wrat` runs the global-hotkey daemon at login,
  # equivalent to `wrat service install`, managed by brew instead.
  service do
    run [opt_bin/"wrat", "daemon"]
    keep_alive true
    log_path var/"log/wrat-daemon.log"
    error_log_path var/"log/wrat-daemon.log"
  end

  def caveats
    <<~EOS
      Run `wrat setup` for the guided onboarding
      (engine install, model download, mic check, global hotkey).

      Start the hotkey daemon at login with either:
        wrat service install         (LaunchAgent, managed by wrat)
        brew services start wrat     (managed by Homebrew)
      Pick one, not both.

      Desktop audio: macOS 14.2+ records system audio natively, nothing to
      install. On older macOS, or to route a single app, add a loopback
      driver (formulas can't depend on casks, so it's separate):
        brew install --cask blackhole-2ch
    EOS
  end

  test do
    assert_match "wrat", shell_output("#{bin}/wrat --version")
  end
end
