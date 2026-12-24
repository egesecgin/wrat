# Releasing

Two repositories, released separately, each with its own version:

| Repository | What it ships | Release files |
| --- | --- | --- |
| `egesecgin/wrat` | the terminal tool `wrat` (and `wrat-core`) | `wrat-<target>.tar.gz` for macOS arm64, macOS x86_64, Linux x86_64, Linux arm64; `wrat-x86_64-pc-windows-msvc.zip`; `SHA256SUMS`; `latest.json` |
| `egesecgin/wrat-app` | the Mac app `Wrat.app` | `Wrat.dmg` (people), `Wrat-macos.zip` (updates), both universal; `SHA256SUMS`; `latest.json`; `THIRD-PARTY-LICENSES.txt` |

`latest.json` is the update feed. Every installed copy reads it from
`https://github.com/egesecgin/<repo>/releases/latest/download/latest.json`,
which GitHub serves from the newest **published** release. A draft, a
pre-release or a private repository is invisible to it: installed copies see
"no update" and say nothing.

## Every release, once set up

1. Under `## Unreleased` in `CHANGELOG.md`, write what changed. That text is
   the release notes and what the app's About page shows.
2. `scripts/release.sh 0.3.0 --push`
   (bumps the version in `Cargo.toml`, dates the changelog, commits, tags
   `v0.3.0` and pushes; without `--push` nothing leaves your machine).
3. The `release` workflow builds everything and makes a **draft** release.
   Open it on GitHub (Releases), download the DMG or archive and try it.
4. Press **Publish release**. From that moment every copy finds it: the app
   within a day (or at once with About > Check now / the menu bar's
   "Check for updates…"), the terminal tool at its next daily check or
   `wrat update`.

Release `wrat` before `wrat-app` when the app needs a new `wrat-core`: the app
builds against `wrat` at the head of its `main` branch.

## One-time setup

### 1. What to get from Apple

The certificate the app is signed with today, "Apple Development", only works
on Macs registered to your team. For strangers' Macs to open it, and for the
app to update itself, it must be signed with a **Developer ID Application**
certificate and notarized by Apple:

1. A paid **Apple Developer Program** membership (99 USD a year,
   <https://developer.apple.com/programs/enroll/>). A free "Personal Team"
   cannot make Developer ID certificates. Your team ID is the 10 characters in
   brackets after your name, e.g. `MZW45LZ67H`; keep the same team, because
   the updater only accepts a new version signed by the same team as the
   installed one.
2. The certificate: Xcode > Settings > Accounts > your Apple ID > Manage
   Certificates > **+** > **Developer ID Application** (only the account holder
   can). It lands in your login keychain. Check:

   ```sh
   security find-identity -v -p codesigning
   # "Developer ID Application: Your Name (MZW45LZ67H)"
   ```
3. Export it for CI: Keychain Access > My Certificates > right-click
   "Developer ID Application: …" > Export > `.p12`, with a password of your
   choosing. Keep the file out of every repository.
4. An **app-specific password** for notarization: <https://account.apple.com>
   > Sign-In and Security > App-Specific Passwords > **+**, name it `wrat notary`.

### 2. Repository secrets

In **both** repositories (Settings > Secrets and variables > Actions), or with
`gh`:

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATE_P12` | the `.p12`, base64: `base64 -i DeveloperID.p12 \| pbcopy` |
| `MACOS_CERTIFICATE_PASSWORD` | the password from the export |
| `MACOS_SIGN_IDENTITY` | `Developer ID Application: Your Name (MZW45LZ67H)` exactly as `security find-identity` prints it |
| `APPLE_ID` | the Apple ID email of the developer account |
| `APPLE_TEAM_ID` | `MZW45LZ67H` |
| `APPLE_APP_PASSWORD` | the app-specific password |

```sh
for repo in egesecgin/wrat egesecgin/wrat-app; do
  base64 -i DeveloperID.p12 | gh secret set MACOS_CERTIFICATE_P12 --repo $repo
  gh secret set MACOS_CERTIFICATE_PASSWORD --repo $repo     # prompts for the value
  gh secret set MACOS_SIGN_IDENTITY --repo $repo
  gh secret set APPLE_ID --repo $repo
  gh secret set APPLE_TEAM_ID --repo $repo --body MZW45LZ67H
  gh secret set APPLE_APP_PASSWORD --repo $repo
done
```

Without these the workflows still run and still make a draft. The app is then
signed ad hoc: it opens on another Mac only after right-click > Open (or
System Settings > Privacy & Security > Open Anyway), and it cannot update
itself; its update check says there is a new version and opens the download
page. The terminal binaries work either way (`curl` does not quarantine them).

### 3. While `wrat` is private: let the app's CI fetch `wrat-core`

`wrat-app` depends on `wrat-core` by git (`egesecgin/wrat`, branch `main`).
While that repository is private, the app's workflows need a token to clone it:

1. <https://github.com/settings/personal-access-tokens/new>: a fine-grained
   token, Repository access: **Only select repositories** > `egesecgin/wrat`,
   Permissions: **Contents: Read-only**. Expiry as short as you like.
2. `gh secret set CORE_REPO_TOKEN --repo egesecgin/wrat-app`

Once `wrat` is public, delete the secret; nothing else changes.

### 4. Making the repositories public

The updater needs this: a private repository answers 404 to everyone else,
which installed copies read as "no update".

1. Look through the history for anything that should not be public (keys,
   personal paths). `git log -p | grep -iE 'api[_-]?key|secret|token'` is a
   start.
2. `wrat` first (the app's build fetches it), then `wrat-app`:

   ```sh
   gh repo edit egesecgin/wrat --visibility public --accept-visibility-change-consequences
   gh repo edit egesecgin/wrat-app --visibility public --accept-visibility-change-consequences
   ```
3. Delete `CORE_REPO_TOKEN` from `wrat-app`.

### 5. The first release

Copies installed before the updater existed (0.2.0 and earlier) cannot update
themselves: everyone installs the first release with the updater by hand,
once. After that, updates arrive by themselves.

1. Merge the work branches into `main` in both repositories.
2. In `wrat`: `scripts/release.sh 0.3.0 --push`, check the draft, publish.
3. In `wrat-app`: `scripts/release.sh 0.3.0 --push`, check the draft
   (`spctl --assess --verbose /Volumes/Wrat/Wrat.app` should say
   "source=Notarized Developer ID"), publish.
4. Check the feeds:

   ```sh
   curl -sL https://github.com/egesecgin/wrat/releases/latest/download/latest.json
   curl -sL https://github.com/egesecgin/wrat-app/releases/latest/download/latest.json
   ```
5. Install it yourself: the DMG for the app, and for the terminal tool
   `curl -fsSL https://raw.githubusercontent.com/egesecgin/wrat/main/install.sh | sh`.

To build a draft again for an existing tag: Actions > release > Run workflow,
with the tag (e.g. `v0.3.0`).

### 6. Homebrew (optional)

`packaging/homebrew/` in each repository holds a template: the formula for
the terminal tool (in `wrat`) and the cask for the app (in `wrat-app`). Make a
tap repository `egesecgin/homebrew-wrat`, copy them to `Formula/wrat.rb` and
`Casks/wrat-app.rb`, and for each release set `version` and the `sha256`
lines from the release's `SHA256SUMS`:

```sh
gh release download v0.3.0 --repo egesecgin/wrat --pattern SHA256SUMS --output -
```

`packaging/scoop/wrat.json` is the same for Scoop on Windows: a bucket
repository `egesecgin/scoop-wrat` with it under `bucket/`, `version`, `url` and
`hash` set per release.

Then `brew install egesecgin/wrat/wrat` and
`brew install --cask egesecgin/wrat/wrat-app`. `wrat update` notices a
Homebrew install and says `brew upgrade wrat` instead of replacing it.

## How an update reaches people

**The app.** At launch and once a day it fetches the feed. A newer version is
downloaded into `~/Library/Caches/wrat/updates` and its sha256 checked against
the feed. Installing unzips it next to the running app, checks that its
signature is valid, that it is signed by the same team and under the same
bundle id as the running app, and that it says the version the feed promised;
then the two bundles are exchanged in one atomic rename, the result is checked
again in place (and exchanged back if that fails), and the app relaunches.
With "Install updates automatically" on (the default), this happens between
takes while the window is closed; otherwise About shows "Install and
relaunch". A copy that cannot update itself (ad-hoc signature, a folder it may
not write) shows "Open download page" instead.

**The terminal tool.** At most once a day, in the background, it fetches its
feed; when it quits it prints one line if a newer version is out. `wrat update`
downloads the archive for this OS and architecture, checks its sha256, and
replaces the running executable with one rename, keeping its permissions. On
Windows the running `wrat.exe` is renamed aside first and deleted at a later
start.
Installed with Homebrew, Scoop or cargo, it prints the command to run instead.
Switch the daily check off with `"updates": {"check": false}` in the settings
file or `WRAT_NO_UPDATE_CHECK=1`.

## Testing without publishing

`scripts/test-update-e2e.sh` (in `wrat-app`) serves a feed and a zipped newer
copy of the debug build from a local server and runs the updater on a scratch
copy of the app: it must install a properly signed update, and refuse one with
a wrong checksum and one signed by someone else. Only debug builds accept the
local server (`WRAT_UPDATE_ORIGIN=http://127.0.0.1:<port>`); release builds
talk to GitHub only.

```sh
cargo build && scripts/test-update-e2e.sh
```

## Loose ends

- `wrat-app`'s `Cargo.lock` is kept out of commits, so its CI resolves
  dependencies afresh (Rune stays pinned by its rev). Commit the lock file to
  make app builds reproducible.
