# wrat

**w**hisper + **rat**atui. Tap a key, talk, tap again, your words are on the clipboard.

wrat is a tiny terminal app for voice-to-text. Hit a global hotkey from
anywhere, a little window pops up and starts recording with a live audio
visualizer, tap the key again and the transcript lands in your clipboard.
That's the whole thing. One ~3 MB binary, no background bloat, transcription
runs on your machine or in the cloud, your call.

```
 ● REC 00:07   rings · synthwave           MacBook Air Microphone   MLX Whisper · large-v3-turbo
 ████████████████████▌···························································
        ╭───╮    the audio you're speaking, drawn live
     ╭──╯   ╰──╮
 enter transcribe  ·  v view  ·  t theme  ·  h history  ·  s settings  ·  q quit
```

## Why

I wanted dictation that's one keystroke away, doesn't phone home unless I let
it, and is actually nice to look at while I talk. Everything else felt like a
heavy GUI app or a cloud-only subscription. So, terminal it is.

## Install

macOS or Linux:

```sh
cargo install --path .
```

Then run `wrat` once, it walks you through picking an engine, a model, your
mic, and a global hotkey. First launch does all the setup for you.

(Homebrew tap + a one-line installer live in `extras/` if you'd rather.)

## The flow

1. Bind a hotkey in setup (a plain **ctrl+shift** tap works, so does any
   combo with a key).
2. Tap it anywhere → window appears, already recording.
3. Talk. Watch the waveform do its thing.
4. Tap again → transcript copied, quick "done" animation, then it settles
   into a small "copied" badge, right where and how big you left the window.
   Tap again for a new take, `h` to read what it heard, `q` when you actually
   want it gone.

Or **hold** the hotkey instead of tapping it: it records exactly as long as
you hold it and transcribes on release. Two more optional hotkeys in
settings pin the source for that take, one for **system audio**, one for
**mic + system**, whatever the default source is.

Drag an audio or video file onto the window (or `wrat talk.mp4`) and it
transcribes that instead. Long recordings, big files, handled, it compresses
before upload.

## Recording desktop audio

Settings, options, **record** switches between **microphone**, **desktop
audio**, and **mic + desktop** (mixed into one track).

On **macOS 14.2+** and **Windows** this needs nothing installed: wrat asks the
system for an input stream on your output device, which becomes a CoreAudio
process tap or WASAPI loopback. macOS will ask once for permission, and you
have to grant it under System Settings, Privacy & Security, **Screen & System
Audio Recording**. Without it Apple's tap returns pure silence and never errors,
so wrat tells you that's what happened instead of pretending it heard nothing.

On **Linux**, PulseAudio and PipeWire already expose a `Monitor of ...` input;
wrat picks it up automatically.

On older macOS, or to route a single app, use a loopback driver. The
installer offers it (never forces it, it needs your password), or:

```sh
brew install --cask blackhole-2ch
```

BlackHole only hears what you send into it, so wrat uses it when it *is* your
output (or when you pick it explicitly), and the native tap otherwise. To hear
things while BlackHole records, make a Multi-Output Device in Audio MIDI Setup
(your speakers plus BlackHole) and select that as the output.

## Engines

Pick whatever fits. On-device or cloud, swap anytime in settings.

| | engine | notes |
|---|---|---|
| local | **Parakeet** | NVIDIA's Parakeet on MLX, the fastest on Apple Silicon, `uv tool install parakeet-mlx` |
| local | **MLX Whisper** | fast on Apple Silicon, `pip install mlx-whisper` |
| local | **whisper.cpp** | everywhere, `brew install whisper-cpp` |
| cloud | **OpenAI · Groq · Mistral · Fireworks · ElevenLabs · Deepgram** | paste an API key, done |

Models download in-app with a progress bar. Setup even sizes up your machine
and tells you whether local is a good idea or the cloud will be happier.

## The fun part

Twelve live visualizers, spectrogram, ridgeline, bars, oscilloscope, a spinning
polar scope, particle swarm, glyph rain, doom fire, plasma, a warp starfield,
more. Five color themes. `v` cycles views, `t` cycles themes, or turn on
**surprise me** and get a random combo every launch. Copying a transcript plays
a randomly-picked, seed-varied finish animation (rings, kaleidoscope, bloom,
ripple, spiral, or pin one of them in settings). The whole thing is pixel art,
chunky frames, a pixel font for the clock and headings, down to the app icon.
It's a terminal app that looks like a toy synth, on purpose.

## Keys

| key | does |
|---|---|
| `enter` / `space` | stop + transcribe |
| `v` / `t` | next visualizer / theme |
| `h` | history (browse past transcripts, `enter` re-copies) |
| `s` | settings |
| `r` | record again |
| `q` / `esc` | quit |

Mouse works too, hover, click, scroll, right-click for dropdowns.

## Where things live

- config: `~/.config/wrat/config.json` (macOS: `~/Library/Application Support/wrat/`)
- kept recordings (optional): same folder, saved as small `.m4a`
- history: `history.jsonl` next to the config

## macOS app

```sh
wrat app install
```

Adds a real `Wrat.app` to your Applications so Spotlight can launch it too,
separate from the hotkey, for when you just want to poke at settings or history.

## Under the hood

Rust, [ratatui](https://ratatui.rs) for the interface, `cpal` for audio,
`realfft` for the spectrum, `ureq` for the cloud calls. No async runtime, no
GUI toolkit, no image library, about 3 MB of binary.

[ARCHITECTURE.md](ARCHITECTURE.md) has the module map, what every dependency is
there for, and the platform quirks I hit (macOS privacy folders silently
killing login agents, Carbon event loops, why a terminal window can't float).

## License

MIT
