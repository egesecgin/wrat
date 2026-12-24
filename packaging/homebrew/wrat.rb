# Homebrew formula for the wrat terminal tool: a template.
#
# Lives in a tap (a repository named homebrew-wrat, e.g. egesecgin/homebrew-wrat,
# as Formula/wrat.rb). For each release, set `version` and the four sha256
# values from the release's SHA256SUMS; RELEASING.md has the commands.
# Then: brew install egesecgin/wrat/wrat
class Wrat < Formula
  desc "Record, watch your voice, get text: a terminal dictation tool"
  homepage "https://github.com/egesecgin/wrat"
  version "0.2.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/egesecgin/wrat/releases/download/v#{version}/wrat-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_OF_wrat-aarch64-apple-darwin.tar.gz"
    end
    on_intel do
      url "https://github.com/egesecgin/wrat/releases/download/v#{version}/wrat-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_OF_wrat-x86_64-apple-darwin.tar.gz"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/egesecgin/wrat/releases/download/v#{version}/wrat-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256_OF_wrat-x86_64-unknown-linux-gnu.tar.gz"
    end
    on_arm do
      url "https://github.com/egesecgin/wrat/releases/download/v#{version}/wrat-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256_OF_wrat-aarch64-unknown-linux-gnu.tar.gz"
    end
    depends_on "alsa-lib"
  end

  def install
    bin.install "wrat"
    doc.install "README.md", "THIRD-PARTY-LICENSES.txt"
  end

  def caveats
    <<~EOS
      Updates come with `brew upgrade wrat` (`wrat update` says so too).
      Guided setup: wrat setup
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/wrat --version")
  end
end
