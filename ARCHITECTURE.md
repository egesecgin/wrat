# How wrat is put together

A map of the codebase for anyone (including future me) who needs to change
something and wants to know where to look first.

## The shape of it

Three kinds of threads, no async runtime:

1. **The audio callback**, owned by the OS audio backend. It downmixes to mono,
   resamples to 16 kHz and writes i16 straight into a wav file as sound
   arrives. Nothing is buffered in memory, so a recording is limited by disk,
   not RAM.
2. **The UI thread**, a plain loop: read input, tick at ~30 fps, draw. One FFT
   per tick feeds the visualizers.
3. **Worker threads**, spawned per job: one transcription, one model download.
   They report back over channels; the UI never blocks.

The flow, end to end:

```
mic ───────────────► track 0 ──► 16 kHz mono wav on disk
system (tap / pipe) ► track 1 ──┘ (mixed in when recording both)
each track ──► ring buffer ──► fft ──► its own Scene ──► its own graph
[stop] ──► archive to m4a ──► engine (local binary or cloud API) ──► raw text
raw text ──► fillers, dictionary, snippets, AI rewrite ──► clipboard + history
                                                     └──► paste into your app
```

## Modules

| file | what it does |
|---|---|
| `main.rs` | argument parsing (hand-rolled, no clap), terminal setup, subcommands |
| `app.rs`, `app/` | all state and input handling; the only place that mutates anything |
| `audio.rs` | capture, tracks, streaming resampler, choosing where system audio comes from |
| `systap.rs` | macOS: the global audio tap and the helper app that runs it |
| `scene.rs` | everything one signal needs to be drawn: spectrum, particles, phases |
| `polish.rs` | transcript clean-up: fillers, dictionary, snippets, AI rewrite |
| `paste.rs` | putting text back into the app you came from |
| `dsp.rs` | FFT, spectrogram columns, log-frequency bands, oscilloscope trigger |
| `engine/` | transcription backends, keyed by id string |
| `engine/cloud.rs` | one multipart client covering six providers |
| `media.rs` | file input, format conversion, m4a archiving |
| `history.rs` | append-only JSONL transcript log |
| `config.rs` | settings on disk |
| `clipboard.rs` | copy, with the Linux daemonizing-helper preference |
| `onboard.rs` | first-run wizard logic, hotkey targets, terminal launch script |
| `daemon.rs` | the global-hotkey listener process, key-state polling per platform |
| `service.rs` | install the daemon as a login service per platform |
| `macapp.rs` | generate the macOS `.app` bundle |
| `desktop_entry.rs` | the same for Linux (`.desktop`) and Windows (Start menu) |
| `icon.rs` | the app icon, drawn from geometry per size, and a tiny PNG writer |
| `branding.rs` | the interlocked pixel logo grid for the TUI |
| `ui/` | rendering only, takes `&App`, mutates nothing |

`app.rs` is the big one. It's a state machine over `Screen` (record,
transcribing, result, tucked, settings, history, onboarding, look, clean-up).
The look and clean-up screens already live in `app/`; if it keeps growing,
splitting settings and history out the same way is the obvious next cut.

## Dependencies, and why each one is here

Kept deliberately small, the whole binary is about 3 MB.

| crate | used for | why not something else |
|---|---|---|
| `ratatui` | all terminal drawing | the reason this project is fun |
| `crossterm` | keys, mouse, raw mode | what ratatui speaks |
| `cpal` | microphone and loopback capture | portable, no C deps to build |
| `hound` | writing wav | tiny, does exactly one thing |
| `realfft` | the spectrum | real-input FFT, half the work of a complex one |
| `hound` + `realfft` | | together they replace a whole audio framework |
| `ureq` | cloud API calls | blocking HTTP; avoids pulling in tokio for six POSTs |
| `serde`/`serde_json` | config and history | the obvious choice |
| `arboard` | clipboard | with a shell fallback on Linux, see `clipboard.rs` |
| `dirs` | per-platform paths | so config lands where each OS expects |
| `global-hotkey` | OS-wide key registration | wraps Carbon/RegisterHotKey/XGrabKey |

Deliberately **not** used: tokio (nothing here needs async), clap (40 lines of
matching is enough), any image crate (the app icon is rasterized by hand and
handed to macOS's own `sips`), any GUI toolkit.

External tools, looked up at runtime and never required to build:
`ffmpeg`/`afconvert` for format conversion, `mlx_whisper` or `whisper-cli` for
local transcription, `sips`/`iconutil` for the macOS icon.

## Platform notes worth knowing before you touch them

These were all found the hard way.

- **A macOS login agent whose binary sits in `~/Documents`, `~/Desktop` or
  `~/Downloads` is suspended before `main` runs.** Those folders are privacy
  protected, launchd can't answer the prompt, so the daemon simply never
  starts and nothing is logged. `service install` refuses to set that up and
  points at `cargo install --path .` instead.
- **Carbon hotkey events need Carbon's own event loop.** `CFRunLoopRun()` never
  dispatches them; `RunApplicationEventLoop()` does.
- **Modifier-only hotkeys (a bare ctrl+shift tap) can't be registered** through
  the normal API. wrat polls key state instead (`CGEventSourceFlagsState`,
  `GetAsyncKeyState`, `XQueryKeymap`), which needs no input-monitoring
  permission, unlike an event tap.
- **macOS system audio fails silently.** Without the permission a process tap
  doesn't error, it delivers perfect digital zeros. The permission belongs to
  the *responsible process*, which for anything run in a terminal is that
  terminal, and whether you ever see a prompt depends on which terminal it is.
  So the tap runs in a helper bundle with its own usage string, started through
  LaunchServices so it is responsible for itself, and sends samples back over a
  FIFO. A new binary is a new identity to TCC, so the helper is only recopied
  when `HELPER_VERSION` changes. Creating the tap blocks while the dialog is up.
- **cpal's own loopback isn't enough on macOS.** It taps one output device, and
  refuses any device with an input side (it opens that mic instead), which rules
  out most headsets. Hence a global tap.
- **`subsec_nanos` on macOS is a multiple of 1000.** So `seed % 5` is always 0.
  Run anything random through `viz::fresh_seed`.
- **Phases must be integrated.** `time * speed` jumps by `time * delta` whenever
  the speed changes, further the longer the app has been open.
- **Terminal output is the performance budget.** Every changed cell is bytes the
  terminal's GPU has to render, far more than the math costs. The washy views
  simulate at 15 Hz into a grid of 16 colour steps; that took plasma from about
  2100 KB/s of output to about 100.
- **On macOS a killed process with unread pty output won't finish exiting.** Close
  the master side in test harnesses, or `waitpid` hangs.
- **Terminal.app's AppleScript clamps window positions to non-negative
  coordinates**, so restoring onto a display above or left of the main one goes
  through System Events. It also misapplies the first move when the window is
  still on another display, which is why bounds get set twice.
- **A terminal window cannot float above other applications.** Terminal rejects
  the `floating` property outright; real always-on-top needs a native window.
  wrat raises its own window on every hotkey tap instead.
- **Pure Wayland has no app-settable global hotkeys**, the compositor owns
  them, so wrat writes a compositor binding rather than running its daemon.

## Testing this thing

`cargo test` covers the logic that has bitten before: animation bounds, random
rolls, text contrast, filler removal, the piped audio route end to end, and a
repaint budget for the heavy views. The rest is interactive audio, and those
failures are integration-shaped. What actually catches them:

- `wrat audio-check` on the real machine;
- drive the binary through a pty with a real window size, script keypresses,
  and assert on the rendered output;
- transcribe a known file end to end and check the clipboard;
- for physics-ish code (the particle swarm), port the tick math to a throwaway
  script and measure whether it still behaves after a few thousand frames.
