# Changelog

Each release's section here is its release notes, and what `wrat update` and
the app's About page show. `scripts/release.sh <version>` turns "Unreleased"
into that version's heading.

## Unreleased

## 0.5.0 - 2026-12-24

### New

- Words appear while you talk, from a small speech model on your machine.
- `wrat meeting` records a call and writes down who said what, with a summary.
- A meeting shows what is being said, and one cut short can be written up later.
- Subtitles: `wrat film.mp4 --srt`, also `--vtt`, `--md` and `--txt`.
- `wrat note` adds a take to a Markdown file, such as an Obsidian daily note.
- Say "new line", "new paragraph" or "scratch that" to shape the text.
- Ending with "send it" can press Return after the paste. Off until turned on.
- `r` in the history rewrites an old take, `u` brings back what you said.
- `wrat paste-last`, or a hotkey of your choice, pastes the last take again.
- Builds for Windows x86_64 and Linux arm64, and a PowerShell installer.
- `wrat update` works on Windows, also while wrat runs.

### Changed

- Linux and Windows no longer propose `ctrl+x`, which took Cut away everywhere.
- On Wayland, setup offers bindings for your compositor and not the listener.
- The Linux x86_64 build runs on any processor with AVX2.
- An update check without an answer says so. It used to say "up to date".

### Fixed

- Takes saved while the history is being edited are no longer lost.
- Deleting a take in the history removes that take and nothing else.
- Files opened in the terminal go through the dictionary and the rewrite.
- Long files opened in the terminal are cut up for cloud engines.
- ElevenLabs and Whistle are told the language you chose.
- A hotkey with a typo in it no longer stops the other hotkeys.
- A key combination taken from another shortcut is no longer bound to both.
- Windows: the listener hears its hotkeys and runs without a window.
- Windows: pasting goes to the window you came from and nowhere else.
- Windows: pauses in system audio are kept.
- Wayland: a second press of a `wrat --hotkey` binding stops the take.
- Linux: copied text stays while wrat runs when no clipboard tool is there.
- macOS: the hotkey no longer stops for 30 seconds after an update.
- macOS 11 to 14: whisper.cpp no longer calls functions those systems lack.
- X11: tapping the hotkey again brings the wrat window to the front.

## 0.4.0 - 2026-12-09

### New

- Bundled Cactus Whistle fallback (`Contents/Resources/whistle`) so Wrat.app works offline immediately with zero downloads.
- Curated ultra-fast 4-bit Apple Silicon MLX cleanup model recommendations (`Qwen3-0.6B-4bit`, `LFM2.5-1.2B-Instruct-4bit`, `gemma-3-1b-it-4bit`, `Qwen3-1.7B-4bit`).
- Smart per-app cleanup presets (17 macOS apps) and 7 curated 1-click prompt presets (`Email`, `Casual`, `Bullet notes`, `Dev & code`, `AI prompt`, `Concise`, `Light grammar`).

### Changed

- Sharpened built-in rewrite style prompts to remove fillers, resolve mid-sentence self-corrections, and return only clean text without preambles.

## 0.3.1 - 2026-12-04

### Changed

- Onboarding now proposes `Control+X` as the first default dictation shortcut preset.

## 0.3.0 - 2026-11-25

### New

- A new look for the terminal tool: tabs, framed panels, a status line and a
  key bar, a level meter beside the graph, and themes that follow your
  terminal or one of the named palettes. `?` lists every key on any screen.
- Clean mode: clean up every take, none, or only the takes you mark by
  pressing `c` while recording. An unmarked take is pasted as you said it.
- Hands-free lock: while holding the shortcut, let go and tap it again to keep
  recording; the next press stops. Off unless you switch it on.
- Edit selection: select text, say how to change it, and the edit is pasted
  over it. Your clipboard is put back afterwards.
- History search: any word order, phrases in quotes, small typos forgiven,
  newest first. `wrat history` and `wrat search` from the shell.
- Dictionary: names and terms spelled exactly, also passed to the speech
  engine as hints. Replacements: say a phrase, get saved text word for word.
  Styles per app: a style, language and instructions for each app you dictate
  into. All three are edited on the clean-up screen, with import and export.
- Model library: every model with its size and whether it is on disk;
  download with progress, cancel, and delete. Downloads are checked before
  use.
- whisper.cpp is built in, so it works with nothing else installed, and keeps
  its model loaded between takes, which makes each take start faster.
- More AI rewrite providers (OpenRouter, Gemini, NVIDIA, xAI Grok) with live
  model lists, and translation into a chosen language.
- Transcribe an audio or video file with the chosen engine; long files sent
  to a cloud engine are compressed and split.
- Nine colour palettes, plus custom palettes of two to four colours.
- `wrat update` installs the newest release (checksum verified), or names the
  Homebrew or cargo command when one of those installed wrat.
- A one-line notice on exit when a newer wrat is out (checked at most daily;
  off with `"updates": {"check": false}` or `WRAT_NO_UPDATE_CHECK=1`).

### Changed

- Settings are kept between runs, and the settings screen can be left at any
  time. A background helper stands by for the shortcuts.
- Mic and system audio share one graph unless side by side is switched on.
- The terminal has its own theme setting and no longer changes the app's
  colours.
- Settings, history and kept recordings are readable only by you; API keys
  are hidden from logs and error messages.
- The installer checks the release's SHA256SUMS before installing.

### Fixed

- A settings file that cannot be read is set aside and never written over.
- Local engines transcribe the original recording, not a converted copy.
- Quitting with a whisper.cpp model loaded no longer crashes.
- Installing the background service waits for macOS instead of failing to
  start it.

## 0.2.0

- First version published.
