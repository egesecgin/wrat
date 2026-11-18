<p align="center">
  <img src="docs/icon.png" width="128" alt="wrat">
</p>

<h1 align="center">wrat</h1>

<p align="center">
  <b>Press a key. Talk. Your words are there.</b><br>
  Voice dictation that lives in your menu bar.<br>
  Free, open source, and it can run entirely on your own machine.
</p>

<p align="center">
  <img src="docs/shots/capsule-states.png" width="560" alt="the capsule in each state">
</p>

wrat turns your voice into text anywhere on your computer. Press your shortcut from whatever you are doing, say it, press again: the text is on your clipboard, or pasted straight into the app you were in.

While you talk, a small capsule floats above your work. It never takes focus, so the app you are dictating into stays the app you are typing in.

This is the native app. The same engine also runs in a terminal: [wrat](https://github.com/egesecgin/wrat). The two share one settings file and one history, so you can use either, or both.

## What it does

- **Global shortcuts.** Tap to start and stop, or hold to talk. Any key or combination, a pair of modifiers, or a single modifier key such as right ⌥.
- **Two shapes.** A capsule on the edge of the screen, or a window you can drag anywhere and resize.
- **Twelve views, five palettes.** Wave, bars, aura, scope, waterfall, pixel, ridge, rings, lissa, swarm, plasma, warp.
- **On-device or cloud speech.** Whistle, Parakeet, MLX Whisper and whisper.cpp run locally; Groq, OpenAI, Mistral, Fireworks, ElevenLabs and Deepgram use your own API key. Models download in the app.
- **Clean-up.** Remove fillers instantly, or have a model rewrite the take: Ollama, MLX or any OpenAI-compatible server locally, or a cloud provider. Pick a style and add your own instructions.
- **System audio.** Record what the computer is playing, on its own or together with the microphone.
- **History.** Every transcript, one click from the clipboard again.

<p align="center">
  <img src="docs/shots/stage.png" width="560" alt="the stage window in four views">
</p>

<p align="center">
  <img src="docs/shots/window-home-dark.png" width="400" alt="the main window">
  <img src="docs/shots/window-look-dark.png" width="400" alt="the look page">
</p>

## Install

macOS, from source:

```sh
git clone https://github.com/egesecgin/wrat-app
cd wrat-app
./bundle.sh --install
```

That builds `Wrat.app` into `~/Applications`. It needs [Rust](https://rustup.rs); the right toolchain is fetched automatically. The first build takes a few minutes.

On first use macOS asks for the microphone. Pasting into other apps needs wrat enabled under System Settings > Privacy & Security > Accessibility; without it the text waits on the clipboard.

## Privacy

With an on-device engine nothing leaves your machine. There is no account, no telemetry and no server of ours. With a cloud engine, your audio or text goes only to the provider you chose, with your key.

## Under the hood

Rust, on [Rune](https://github.com/anomalyco/rune) for the windows and [wrat-core](https://github.com/egesecgin/wrat) for everything else: recording, the spectrum, engines, clean-up, hotkeys, history.

| file | what it does |
|---|---|
| `main.rs` | wiring: the app, the capsule, the stage window, the menu-bar item |
| `session.rs` | the one thread that records: owns the microphone and the take |
| `viz.rs` | the views, drawn on the CPU into an image streamed to the GPU |
| `capsule.rs`, `stage.rs` | the two shapes |
| `studio.rs` | the main window |
| `icon.rs` | the app icon, drawn from geometry |

`wrat-app --check 6` runs one whole take with no window and prints every step.

macOS is where the app has been run. Windows and Linux are written for but untested.

## License

MIT.
