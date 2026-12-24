<h1 align="center"><img src="assets/brand/mark.svg" width="44" alt=""><br>wrat</h1>

<p align="center">
  Talk to your terminal, get text back.<br>
  The speech model runs on your own machine. macOS, Windows and Linux, free, no account.
</p>

<p align="center">
  <img src="docs/hero.png" alt="wrat recording: a graph of the voice, and under it the words said so far">
</p>

## Install

macOS and Linux, with [Homebrew](https://brew.sh):

```sh
brew install egesecgin/wrat/wrat
```

or without it:

```sh
curl -fsSL https://raw.githubusercontent.com/egesecgin/wrat/main/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/egesecgin/wrat/main/install.ps1 | iex
```

Then run `wrat`. The first time it sets up a model, a microphone and a hotkey. After that it starts recording when you open it.

<details>
<summary>From source, and updating</summary>

<br>

```sh
cargo install --git https://github.com/egesecgin/wrat wrat
```

This needs [Rust](https://rustup.rs), CMake and a C++ compiler, and on Linux the ALSA headers (`libasound2-dev` or `alsa-lib`). The `wrat` on crates.io is somebody else's.

`wrat update` installs the newest release, `brew upgrade wrat` if it came from Homebrew. The install scripts and `wrat update` check every download against its published checksum.

</details>

## A take

<p align="center">
  <img src="docs/recording.gif" alt="A take: the words appear while they are said, then the finished transcript is copied">
</p>

Words appear while you talk. Press Enter and the transcript is on your clipboard.

The live words come from a small model on your machine: Whistle on Apple Silicon, or a tiny or base Whisper. The transcript itself is made from the whole recording by the engine you picked.

"New line", "new paragraph" and "scratch that" do what they say when you pause around them. "A new line of products" stays a sentence.

## From any app

`wrat service install` starts a small listener at login. Hold the hotkey, talk, let go, or tap once to start and once to stop. With auto paste on, the text goes straight into the app you were in.

Notes, meetings and pasting the last take again can have hotkeys of their own, in the settings (`s`).

## Meetings

```sh
wrat meeting
```

<p align="center">
  <img src="docs/meeting.png" alt="A meeting being recorded: who said what, with times, as it is said">
</p>

No bot joins the call. wrat records your microphone and the computer's sound as two tracks, which is how it tells you from everyone else. Everyone else is "Others"; it does not know names. Press Enter at the end and you get a Markdown file. A short one:

```markdown
# Meeting, 24 December 2026, 14:05

## Summary

### To do

- You: call the repair people this afternoon

## Transcript

**Others** 0:00 Next is the coffee machine. It makes a noise.

**You** 0:05 It has made that noise since March.
```

The summary has what was decided, who does what and what is still open. A language model on your machine writes it by itself. A hosted one does only if you turn that on, because it gets the whole transcript. If the laptop dies halfway, `wrat meeting --finish` writes up what was recorded.

Tell people you are recording. In many places you have to.

## Subtitles

```console
$ wrat film.mp4 --srt
film.srt
$ head -7 film.srt
1
00:00:00,000 --> 00:00:02,360
Nobody has opened this door since the war.

2
00:00:03,120 --> 00:00:05,360
Then who is paying the electricity?
```

`--vtt`, `--md` and `--txt` work the same way. Without any of them, `wrat film.mp4` puts the plain transcript on your clipboard.

## Notes

`wrat note` adds a take to the end of a Markdown file. Set the notes file to something like `~/Vault/Daily/%Y-%m-%d.md` and it lands in today's Obsidian note:

```markdown
- 09:05 The tent is behind the ladder.
  Bring a second stove.
```

## Finding it again

<p align="center">
  <img src="docs/history.png" alt="The history: a misspelt search finds three takes about the plumber">
</p>

Press `h`, or run `wrat history plumbr`. Word order, accents and a typo don't matter. `--copy 1` puts the first hit back on the clipboard, `--json` is for scripts.

With a language model set up, `r` rewrites an old take as an email, as notes or however you describe it. `u` brings back what you said.

## Models and clean-up

whisper.cpp is built in, with models from 32 MB to large-v3. Apple Silicon can also run Whistle, Parakeet MLX and MLX Whisper. Or use OpenAI, Groq, Mistral, Fireworks, ElevenLabs or Deepgram with your own key.

Clean-up takes out the ums. A language model can also fix the text in a style you pick or translate it, through Ollama, MLX, any OpenAI-compatible server or a hosted provider. If it fails, you get the transcript as it was.

## Twelve views, fourteen themes

<p align="center">
  <img src="docs/themes.png" alt="All twelve views, each in a different theme">
</p>

None of this makes the transcript any better. `v` changes the view, `t` the theme, and `l` has the rest.

## Where it runs

| | Tested | Not yet, or not at all |
|---|---|---|
| **macOS** Apple Silicon, Intel | Developed and used on Apple Silicon every day | The Intel build is not tested. System audio needs macOS 14.2, or a loopback driver |
| **Windows** x86_64 | On CI machines: installer, global hotkey, paste into another window, background listener, transcribing a file | Nobody has tried a live microphone, system audio or start at login yet |
| **Linux** x86_64, arm64 | Builds and passes its tests on both | Hotkeys and paste have seen little desktop use. Paste needs X11 and `xdotool`; there is none on Wayland |

On Wayland the hotkey is a binding in your compositor, and `wrat setup` gives you the line for it. System audio on Linux needs `parec`, `pw-cat` or `ffmpeg`. The Linux builds need glibc 2.35, and x86_64 on Linux and Windows needs AVX2.

If you have a Windows machine and a microphone, you could be the first. [Tell me how it went](https://github.com/egesecgin/wrat/issues).

## Privacy

With a local engine and local clean-up, your voice and your words stay on your machine. What can leave it:

- To a cloud engine, if you pick one: the audio, and your dictionary as a hint where the provider takes one.
- To a hosted language model, if you pick one: the transcript, your instructions and your dictionary. Meetings go to it only if you turn that on.
- To the provider you picked: a request for its list of models.
- To huggingface.co: the download of a model you asked for.
- To GitHub, once a day: a check for a new version. `WRAT_NO_UPDATE_CHECK=1` turns it off.

There is no telemetry and no server of ours. Recordings are deleted once transcribed unless you turn on "keep recordings".

## The Mac app

[wrat-app](https://github.com/egesecgin/wrat-app) is wrat without the terminal: a menu bar item and a small capsule over your work, with the same settings and history.

## Working on it

[CONTRIBUTING.md](CONTRIBUTING.md) says how to build it and send a change, [ARCHITECTURE.md](ARCHITECTURE.md) is the map. MIT licensed, see [LICENSE](LICENSE).
