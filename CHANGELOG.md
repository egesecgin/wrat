# Changelog

Each release's section here is its release notes, and what `wrat update` and
the app's About page show. `scripts/release.sh <version>` turns "Unreleased"
into that version's heading.

## Unreleased

- `wrat update` installs the newest release (checksum verified), or names the
  Homebrew or cargo command when one of those installed wrat.
- A one-line notice on exit when a newer wrat is out (checked at most daily;
  off with `"updates": {"check": false}` or `WRAT_NO_UPDATE_CHECK=1`).
- The installer checks the release's SHA256SUMS before installing.

## 0.2.0

- First version published.
