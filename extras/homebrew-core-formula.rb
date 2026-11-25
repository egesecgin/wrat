# Homebrew CORE formula (build-from-source), for submitting wrat to the
# official Homebrew/homebrew-core repository, where `brew install wrat` works
# with no tap.
#
# What homebrew-core requires (their acceptable-formulae policy):
#   - open-source license (MIT: yes) and a stable, tagged release
#   - builds from source (this file), no shipping your own binaries
#   - "notability": the project should show real-world use; the informal
#     bar reviewers apply is roughly >=75 GitHub stars or >=30 forks or
#     inclusion in other distros. Grow the tap install base first.
#   - `brew audit --strict --new --online wrat` must pass
#
# There is no separate safety application, the audit + human review by
# Homebrew maintainers IS the process. CLI tools installed via brew are not
# Gatekeeper-quarantined, so no Apple notarization is involved either.
#
# Submission steps once notable:
#   brew tap homebrew/core --force
#   cp this file $(brew --repository homebrew/core)/Formula/w/wrat.rb
#   (update url+sha256 for the release tarball: shasum -a 256 <tag>.tar.gz)
#   brew install --build-from-source wrat && brew test wrat
#   brew audit --strict --new --online wrat
#   git checkout -b wrat-0.2.0, commit "wrat 0.2.0 (new formula)", open PR
class Wrat < Formula
  desc "Voice to clipboard in one keystroke - terminal whisper recorder"
  homepage "https://github.com/egesecgin/wrat"
  url "https://github.com/egesecgin/wrat/archive/refs/tags/v0.2.0.tar.gz"
  sha256 "SHA_SOURCE_TARBALL"
  license "MIT"
  head "https://github.com/egesecgin/wrat.git", branch: "main"

  depends_on "rust" => :build

  on_linux do
    depends_on "alsa-lib"
  end

  def install
    system "cargo", "install", *std_cargo_args(path: "crates/tui")
  end

  service do
    run [opt_bin/"wrat", "daemon"]
    keep_alive true
    log_path var/"log/wrat-daemon.log"
    error_log_path var/"log/wrat-daemon.log"
  end

  def caveats
    <<~EOS
      Run `wrat setup` for the guided onboarding.

      Desktop audio: macOS 14.2+ records system audio natively, nothing to
      install. On older macOS, or to route a single app, add a loopback
      driver (formulas can't depend on casks, so it's separate):
        brew install --cask blackhole-2ch
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/wrat --version")
  end
end
