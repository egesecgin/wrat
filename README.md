<h1 align="center"><img src="assets/brand/mark.svg" width="44" alt=""><br>wrat</h1>

<p align="center">
  <b>Voice dictation in your terminal, on your own speech models, and it looks gorgeous doing it.</b><br>
  Press a key, talk, and your words are on the clipboard. Free, open source, no account.
</p>

<p align="center">
  <img src="docs/hero-views.gif" alt="wrat recording live in warp (synthwave) and matrix (citrus) side by side">
</p>

<p align="center">
  <img src="docs/hero.png" alt="wrat recording in the spectrum theme, with the history and model library beside it">
</p>

wrat (**w**hisper + **rat**atui) is one Rust binary that listens to you and writes it down. The speech model runs on your machine: whisper.cpp is built in, Parakeet and MLX Whisper are a command away on Apple Silicon, and the cloud is there only if you want it. While you talk, your voice turns into a live spectrogram in one of twelve views and fourteen themes, because if you are going to stare at something for thirty seconds it may as well be nice.

## Install

**Homebrew** (macOS and Linux):

```sh
brew install egesecgin/wrat/wrat
```

Update later with `brew upgrade wrat`.

**One-line installer** (macOS and Linux):

```sh
curl -fsSL https://raw.githubusercontent.com/egesecgin/wrat/main/install.sh | sh
```

The installer downloads the release binary for your machine, checks it against the release's `SHA256SUMS` (a mismatch is never installed), puts it in `~/.local/bin` and starts the setup. Update later with `wrat update`. Where there is no prebuilt binary it builds from source with cargo instead.

**Windows** (x86_64), in PowerShell:

```powershell
irm https://raw.githubusercontent.com/egesecgin/wrat/main/install.ps1 | iex
```

It does the same with `SHA256SUMS`, puts `wrat.exe` in `%LOCALAPPDATA%\Programs\wrat` and adds that folder to your PATH. No administrator needed. Update later with `wrat update`.

From source, with [Rust](https://rustup.rs):

```sh
cargo install --git https://github.com/egesecgin/wrat wrat
```

(The `wrat` on crates.io is somebody else's crate, so plain `cargo install wrat` gets you something else entirely.) Building needs CMake and a C++ compiler for the built-in whisper.cpp, and on Linux the ALSA headers (`libasound2-dev` on Debian and Ubuntu, `alsa-lib` on Arch).

**Where it runs.** Release builds are made for macOS on Apple Silicon and Intel, Linux on x86_64 and arm64, and Windows on x86_64. macOS is where wrat is developed and used every day. Linux and Windows are built and tested in CI but see far less real use, and the Windows build is new, so please [open an issue](https://github.com/egesecgin/wrat/issues) when something is off. The Linux builds need glibc 2.35 (Ubuntu 22.04, Debian 12). Linux and Windows on x86_64 need a processor with AVX2, which most have had since 2013.

On Linux, pasting into the app you came from needs `xdotool` and an X11 session. On Wayland the text goes to the clipboard, and the hotkey is a compositor binding that `wrat setup` writes for Hyprland and sway or gives you to copy. System audio needs `parec`, `pw-cat` or `ffmpeg`.

## The first minute

1. Run `wrat`. The first launch opens setup: pick an engine, download a model (with a progress bar), check your microphone, choose a look, set a global hotkey. Every step can be skipped and changed later; `wrat setup` runs it again.
2. Talk. The graph moves with you.
3. Press Enter. The transcript is on your clipboard, and on stdout when you quit.

That's it. Everything below is optional.

<p align="center">
  <img src="docs/recording.gif" width="880" alt="the record screen as a take goes on: the waterfall scrolls with the voice">
</p>

## What it does

**Record and transcribe.** `wrat` starts recording straight away. Enter or space stops and transcribes, `r` records again, `c` copies, `u` swaps the cleaned-up text with exactly what you said.

**Global hotkey.** `wrat service install` runs a small background listener at every login. Tap the hotkey from any app and a wrat window comes up already recording; tap again and the text is on your clipboard, or pasted straight back into the app you were in with auto paste on. `wrat service uninstall` takes it away, `wrat service restart` picks up a new hotkey.

**A launcher.** `wrat app install` puts wrat in Spotlight (or your app menu on Linux, the Start menu on Windows) with its icon, separate from the hotkey.

**Hold to talk, or let it run.** Hold the hotkey and the take lasts exactly as long as you hold it. Turn on the hands-free lock, let go and tap once more, and it keeps going until the next press.

**Mic, system audio, or both.** Record your voice, whatever your computer is playing (a call, a video), or both at once, as one graph or two side by side with their own views. Separate hotkeys can pin the source for one take. `wrat audio-check` listens for a few seconds and tells you plainly what came through.

**Files.** `wrat interview.mp4` transcribes a file instead of recording, or drag one onto the window. Formats the engine can't take are converted with ffmpeg (or afconvert on a Mac), and long files are fine.

**Your models.** whisper.cpp is linked into wrat, so a fresh install transcribes the moment a model lands. The model library lists every size with what it is good at, downloads with progress and cancel, and checks each file's sha256 before using it. On Apple Silicon, **Parakeet MLX** (`uv tool install parakeet-mlx`) is very fast and very good, **MLX Whisper** (`uv tool install mlx-whisper`) covers every Whisper language, and **Whistle** is a 17 MB model that answers almost instantly. Cloud engines (OpenAI, Groq, Mistral, Fireworks, ElevenLabs, Deepgram) work with your own API key. `--engine`, `--model`, `--device` and `--lang` override any of it for one run.

**Clean-up.** Fillers (um, uh) go on-device without any AI. Then an optional rewrite fixes the rambling: pick a style (clean, casual, formal, email, notes, code), add instructions in plain words, translate into another language. Clean every take, only the ones you mark with `c` while recording, or none. A dictionary teaches it your names and jargon, replacements turn a phrase into saved text ("my address" becomes your address), and per-app rules make it casual in Slack and an email in Mail. The rewrite runs locally through [Ollama](https://ollama.com), MLX or any OpenAI-compatible server, or hosted on Groq, Gemini, OpenRouter, NVIDIA, Mistral (all with free tiers), OpenAI, xAI or Fireworks. If a model fails you get the plain transcript and a note saying why, never nothing.

**History.** Every take is kept and searchable. `wrat history meeting thursday` finds it with words in any order, case and accents ignored, and a typo forgiven. `--copy 1` puts the first hit back on the clipboard, `--json` hands it to your scripts, `--today`, `--week` and `--files` narrow it. Inside the app, `h` opens the same search live as you type.

**Make it yours.** `l` opens the look screen with a live preview: twelve views (waterfall, ridge, bars, rings, duo, lissa, matrix, swarm, flame, plasma, warp, scope), fourteen themes, the clock, the meter, the key hints, the animation when your words land. The default theme uses your terminal's own colours; others include a custom palette you make yourself and one that follows the native app.

**Updates.** `wrat update` installs the newest release after checking its checksum (`--check` only looks). Installed with Homebrew, Scoop or cargo, it tells you the command to run instead.

**Every key, one key away.** `?` shows every key of the screen you are on. The mouse works too.

<p align="center">
  <img src="docs/themes.png" alt="the record screen in every theme and every view">
</p>

<p align="center">
  <img src="docs/tour.png" alt="setup, history search, the model library, clean-up, styles per app, the look screen, mic and system audio, and the keys overlay">
</p>

## Privacy

With local engines and a local rewrite, nothing leaves your machine. When something does, it is because you chose it:

- **A cloud speech engine** gets the audio of each take, and your dictionary as a hint for providers that take one.
- **A hosted rewrite** gets the transcript, your style, your instructions and your dictionary.
- **Model lists** are fetched from the provider you picked, so the settings screen can offer what it actually has.
- **Models** download from huggingface.co, only when you ask for one.
- **The update check** reads one small file from GitHub at most once a day. Switch it off with `"updates": {"check": false}` in the settings file or `WRAT_NO_UPDATE_CHECK=1`.

No telemetry, no account, no server of ours. API keys live in a settings file only you can read (`~/Library/Application Support/wrat/` on macOS, `~/.config/wrat/` on Linux, `%APPDATA%\wrat\` on Windows) or in environment variables such as `GROQ_API_KEY`. The history and kept recordings are owner-only too.

## The native app

[wrat-app](https://github.com/egesecgin/wrat-app) is the same wrat as a Mac app: a menu-bar item and a small capsule that floats above your work without taking focus, so the text is pasted right where you were. It shares the settings and the history with the terminal, so use either, or both; when both run, the terminal's hotkey listener hands each press to the app.

## Development

```
crates/core   wrat-core   recording, spectrum, engines, clean-up, hotkeys, history, updates
crates/tui    wrat        the terminal app (ratatui)
```

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
scripts/shots.sh          # every screen from invented data, and the images above
```

[ARCHITECTURE.md](ARCHITECTURE.md) maps the modules and the platform quirks that took longest to find. [CONTRIBUTING.md](CONTRIBUTING.md) says how to send a change, [RELEASING.md](RELEASING.md) how a release is made.

MIT licensed, see [LICENSE](LICENSE). Every release archive carries `THIRD-PARTY-LICENSES.txt` with the licences of everything built in (`scripts/third-party-licenses.py`).
