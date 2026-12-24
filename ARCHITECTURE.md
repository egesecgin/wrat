# How wrat is put together

A map of the codebase for anyone (including future me) who needs to change
something and wants to know where to look first.

## Two crates here, one elsewhere

```
crates/core   wrat-core   everything that isn't drawing
crates/tui    wrat        the terminal app (ratatui)
```

The native app, `wrat-app`, is a third face on `wrat-core` and lives in its own
repository (github.com/egesecgin/wrat-app): it is built on Rune, which pins a
recent toolchain and patches winit and wgpu-hal, and none of that should reach
the terminal build. Nothing in recording, engines, clean-up, hotkeys or history
ever touched the terminal, so it all lives in `wrat-core`. The apps read and
write the same config and history, and can run side by side.

## The shape of it

Three kinds of threads, no async runtime:

1. **The audio callback**, owned by the OS audio backend. It downmixes to mono,
   resamples to 16 kHz and writes i16 straight into a wav file as sound
   arrives. Nothing is buffered in memory, so a recording is limited by disk,
   not RAM.
2. **The UI thread**, a plain loop: read input, tick at ~30 fps, draw. One FFT
   per tick feeds the visualizers.
3. **Worker threads**, spawned per job: one transcription, one model download.
   They report back over channels; the UI never blocks. Live words have one for
   as long as a take runs: it drains the samples since its last pass, so a slow
   pass means fewer passes and never a queue.

The flow, end to end:

```
mic ───────────────► track 0 ──► 16 kHz mono wav on disk
system (tap / pipe) ► track 1 ──┘ (mixed in when recording both)
each track ──► ring buffer ──► fft ──► its own Scene ──► its own graph
the samples on their way to the wav ──► live words (a small model, its own thread)
[stop] ──► archive to m4a ──► engine (local binary or cloud API) ──► raw text
raw text ──► spoken commands ("new line", "scratch that")
         ──► fillers, dictionary, snippets, AI rewrite ──► clipboard + history
                                                     └──► paste into your app
```

## Modules

`crates/tui`:

| file | what it does |
|---|---|
| `main.rs` | argument parsing (hand-rolled, no clap), terminal setup, subcommands |
| `file_cmd.rs`, `meeting_cmd.rs` | `wrat film.mp4 --srt`, `wrat meeting --finish` and `--list`: work without a window |
| `history_cmd.rs` | `wrat history [QUERY]`: the history search, from the shell |
| `update_cmd.rs` | `wrat update`, and the one-line "newer version" notice on the way out |
| `app.rs` | all state and input handling; the only place that mutates anything |
| `app/look.rs` | the look screen: what the record screen shows, previewed live |
| `app/polish_ui.rs` | the clean-up screen and its three list editors |
| `app/meeting.rs`, `app/rewrite.rs` | a meeting from start to file, and `r` in the history |
| `app/demo.rs` | invented windows and a synthetic talker, for tests and screenshots |
| `ui/mod.rs` | rendering only, reads `App`, lays out every screen |
| `ui/viz.rs` | the twelve views, drawn into cells or a braille canvas |
| `ui/spectrogram.rs` | the waterfall: two pixels per cell through half blocks |
| `ui/theme.rs` | the fourteen themes, from the shared palettes and the terminal's own colours |
| `ui/look.rs`, `ui/onboard.rs`, `ui/meeting.rs` | the look, clean-up, setup and meeting screens |
| `ui/pixel.rs` | the 3x5 pixel font of the big clock |
| `examples/shots/` | draws every screen from `app/demo.rs` into SVG and PNG, and the README's windows (`scripts/shots.sh`) |

`crates/core`:

| file | what it does |
|---|---|
| `take.rs` | one finished take: archive, transcribe, clean up. Both apps run exactly this |
| `audio.rs` | capture, tracks, streaming resampler, choosing where system audio comes from |
| `systap.rs` | macOS: the global audio tap and the helper app that runs it |
| `live.rs` | the words while you talk: phrases cut at pauses, a small local model, words kept in place. In a meeting both tracks take turns on it |
| `pauses.rs` | speech or silence, 20 ms at a time: what live words cut at |
| `dsp.rs` | FFT, spectrogram columns, log-frequency bands, oscilloscope trigger |
| `scene.rs` | everything one signal needs to be drawn: spectrum, particles, phases |
| `noise.rs` | deterministic noise and seeds for the scene physics |
| `palette.rs` | the colour palettes, as plain RGB, shared by both apps |
| `engine/` | transcription backends, keyed by id string |
| `engine/quick.rs` | the fast engine live words use: Whistle, else a tiny or base Whisper already here |
| `engine/library.rs` | every downloadable model: pinned URL, size, sha256; downloads with progress and cancel |
| `engine/whisper_cpp.rs` | whisper.cpp, linked in (the default `whisper` feature), model kept warm between takes |
| `engine/parakeet.rs`, `engine/mlx.rs` | Parakeet and MLX Whisper on Apple Silicon, through their CLIs |
| `engine/whistle.rs` | Whistle, a tiny fetched runner and model |
| `engine/cloud.rs` | one multipart client covering six providers |
| `commands.rs` | spoken commands in the raw transcript: line breaks, "scratch that", a final "send it" |
| `polish.rs` | clean-up: fillers, dictionary, replacements, snippets, styles, AI rewrite |
| `paste.rs` | putting text back into the app you came from |
| `meeting.rs` | microphone and system audio recorded apart, then one Markdown file with a summary |
| `segments.rs` | what was said and when: audio cut at its pauses, SRT, VTT, Markdown |
| `history.rs` | append-only JSONL transcript log; `raw` keeps the words as said when an entry was cleaned up or rewritten, `before` the text before a rewrite. `history.lock` is held for every change |
| `notes.rs` | takes added to a Markdown file of yours, under a heading a day |
| `search.rs` | the in-memory history index: any word order, accents, prefixes, one typo |
| `config.rs` | settings on disk, merged on save (see below) |
| `private.rs` | owner-only files and folders: settings, history, recordings |
| `access.rs` | macOS permissions: what is granted, and asking properly |
| `folders.rs` | where settings, data and downloads live, per system |
| `win.rs` | the Win32 calls: windows, key presses, processes, the message loop |
| `clipboard.rs` | copy, with the Linux daemonizing-helper preference |
| `hotkeys.rs` | the global hotkeys, hold-to-talk and the hands-free latch |
| `daemon.rs` | the hotkey listener process, and the signal files it talks through |
| `service.rs` | install the daemon as a login service per platform |
| `onboard.rs` | first-run setup logic, hotkey targets, terminal launch script |
| `update.rs` | the daily update check and a checked, atomic replace |
| `child.rs` | fire-and-forget child processes that never leave zombies |
| `media.rs` | file input, format conversion, m4a archiving |
| `macapp.rs` | `wrat app install` on macOS: the launcher bundle and its icon |
| `desktop_entry.rs` | the same for Linux (`.desktop`) and Windows (Start menu) |
| `icon.rs` | the four-bar icon, drawn from geometry per size, and a tiny PNG writer |

`app.rs` is the big one. It's a state machine over `Screen` (record,
transcribing, result, tucked, settings, history, onboarding, look, clean-up,
meeting). The look, clean-up and meeting screens already live in `app/`; if it keeps growing,
splitting settings and history out the same way is the obvious next cut.

The brand artwork (`assets/brand/`) is the source for the README; `icon.rs`
draws the same shapes in code so the binary needs no image files.

## Dependencies, and why each one is here

Kept deliberately small, the whole binary is about 6 MB.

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
| `whisper-rs` | whisper.cpp, linked in | a fresh install transcribes with nothing else installed |
| `sha2` | checking downloads | models and updates are verified before use |

Deliberately **not** used: tokio (nothing here needs async), clap (40 lines of
matching is enough), any image crate (the app icon is rasterized by hand and
handed to macOS's own `iconutil`), any GUI toolkit.

External tools, looked up at runtime and never required to build:
`ffmpeg`/`afconvert` for format conversion, `parakeet-mlx` or `mlx_whisper` for
the MLX engines (`whisper-cli` only in a build without the `whisper` feature),
`iconutil` for the macOS icon.

## More than one wrat at a time

A wrat is rarely one process: the window behind the hotkey stays resident, the
app may be open, a second window may be too, and the daemon sits behind them.
Three rules keep them from stepping on each other.

- **A save writes only what that process changed.** `Config::save` re-reads the
  file and lays its own changes over it. Writing the whole struct let a window
  that had been open since morning put back every setting changed elsewhere,
  the moment it saved anything (and with "surprise me" on, that is every take).
  Running windows also follow the file, so a change made in one shows in all.
- **Hotkey signals go to whoever holds the pidfile**, not to whichever window
  reads the signal file first.
- **Only one thing listens for the hotkeys.** While the daemon runs, the app
  registers nothing; the daemon hands it each press (`daemon::take_app_signals`).
  Without a daemon the app listens for itself.

The daemon talks through two files in the data folder, one line per event,
always appended (a hold's release can land a tick after its press):

```
signal       → the terminal window holding instance.pid:  toggle [desktop|both|command|note|meeting] | stop
app-signal   → the native app holding its own pidfile:    press [desktop|both|command|search|shortcuts|note|paste-last|meeting] | release
```

When the native app is alive every press goes to it; otherwise a terminal
window gets a toggle, or a new one is launched. "Paste last" needs no window,
so without the app the daemon does it itself. A reader renames the file
before reading it, so nothing appended meanwhile is lost.

## A meeting on disk

While a meeting runs its audio is in `meetings/<unix time>/` in the data
folder: `you.wav`, `others.wav` and a `lock` that the recording wrat holds.
Both files follow one clock, so an input that starts late or drops out leaves
silence and the two stay in step. The headers are brought up to date every two
seconds. The folder goes once the Markdown file is written; one that nobody
holds the lock of was cut short, and `meeting::unfinished` finds it.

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
  The terminal app raises its own window on every hotkey tap instead; the
  native app's capsule is a non-activating panel at status level, which is the
  real thing.
- **`lsappinfo info -only bundleid` may print the whole record.** On current
  macOS it does, with the id on a `bundleID="…"` line. Parse the line, not the
  output (`paste::parse_bundle_id`).
- **A native app can paste without switching apps.** Its window never took
  focus, so cmd+v posted with `CGEventPost` lands in the app you were in. It
  needs Accessibility for the app bundle, and nothing else.
- **Wayland has no app-settable global hotkeys**, the compositor owns
  them, so wrat writes a compositor binding rather than running its daemon.
  `DISPLAY` being set changes nothing: a key grabbed through XWayland is only
  heard while an X11 window has the focus. The compositor starts `wrat
  --hotkey` on every press, so a second one hands over to the first and exits.
- **RegisterHotKey posts to the thread that called it.** The daemon's main
  thread registers and then has to pump messages; parked, it hears nothing.
- **A running .exe can be renamed but not replaced or deleted.** The updater
  moves it aside as `wrat.exe.<time>.replaced` and a later start deletes it.
- **WASAPI loopback goes quiet when nothing plays**: no buffers, not silent
  ones, so the clock stops. wrat plays silence into the output it records.
- **NTFS gives a file put in another's place the old one's creation time** if
  it happens within 15 seconds. `history::file_identity` uses the file index.
- **`canonicalize` on Windows returns `\\?\C:\…`**, which the Run key, shortcuts
  and plain path comparisons do not take. Use `folders::own_exe` or `plain`.

## Testing this thing

`cargo test` covers the logic that has bitten before: animation bounds, random
rolls, text contrast, filler removal, config merging, front-app parsing, the
piped audio route end to end, and a repaint budget for the heavy views. In
wrat-app, `cargo test` draws every view and, with `WRAT_TEST_HOME=1` and `HOME`
set to a scratch folder, clicks through the window's controls and the shortcut
recorder on a headless Rune runtime. The rest is interactive audio, and those
failures are integration-shaped. What actually catches them:

- `wrat audio-check` on the real machine;
- `wrat-app --check 6`: one whole take with no window, every step printed. With
  `WRAT_SYSTEM_CMD` set to something that writes speech as f32le mono 16 kHz
  (`say` and `ffmpeg` will make it), that is a full offline end-to-end test
  that never opens a microphone;
- `WRAT_MIC_CMD` does for the microphone what `WRAT_SYSTEM_CMD` does for system
  audio, and `WRAT_CLIPBOARD_FILE=<path>` puts a file in place of the clipboard:
  with those set the real terminal app runs from start to finish on speech from
  a file;
- `WRAT_PREVIEW=capsule:recording:medium:wave:magma wrat-app --snap out.png`
  (a debug build) draws any state of the app to a PNG;
- drive the binary through a pty with a real window size, script keypresses,
  and assert on the rendered output;
- transcribe a known file end to end and check the clipboard;
- for physics-ish code (the particle swarm), port the tick math to a throwaway
  script and measure whether it still behaves after a few thousand frames.
