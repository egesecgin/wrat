<p align="center">
  <img src="assets/icon.png" width="180" alt="wrat">
</p>

<h1 align="center">wrat</h1>

<p align="center">
  <b>Press a key. Talk. Your words are there.</b><br>
  Free, open-source voice dictation that lives in your terminal.<br>
  No account, no subscription, and it can run entirely on your own machine.
</p>

---

Hi! wrat (**w**hisper + **rat**atui) turns your voice into text anywhere on your computer. Tap a hotkey from whatever you're doing, say what you want to say, tap again, and it's on your clipboard, cleaned up if you like, or pasted straight into the app you were in.

It's one small binary of about 3 MB. It also happens to be really nice to look at while you talk.

```
 ▄▀▄ █▀▀ █▀▀     █▀█ ▄▀▀  ▄  █▀█ ▀▀█                     mic+sys MacBook Air Microphone
 █▀▄ █▀  █       █ █ █▀▄  ▄  █ █   █                  ▀█▀ Parakeet MLX · tdt-0.6b-v3
 ▀ ▀ ▀▀▀  ▀▀     ▀▀▀  ▀▀     ▀▀▀   ▀                            bars + duo · magma
▛▐ mic · bars ▌▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▜▛▐ system · duo ▌▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▜
▌████████████▌·······················▐▌███████▌····························▐
▌            ▔▔                      ▐▌  ⢀⡜⣆⡄      ⡀⡄     ⢰       ⡀        ▐
▌           ▔██        ▔▔    ▔       ▐▌ ⢠⠃⣧⢱    ⢠⡷⣷⢹    ⢀⡿⢇⣦   ⢠⣶⢱⡆        ▐
▌         ▔▔███▔▔▔    ▔██▔  ▔█▄ ▔▔   ▐▌ ⣿⢻⠈⣾⡾⣀ ⣦⣸⣷⡿⣘⣆⣤ ⣾⡾⣿⠞⣜⣄⢀⢰⣧⠿⢺        ▐
▌▔▔▔ ▔▔▔▔▔█▔█████████▔▔███████▔▔█████▐▌ ⡎  ⠃⢱⡗⣷⢡⠛⠃ ⠛⢣⡿⣶⢡⠃⠉ ⣇⢿⢾⣇⠟         ▐
▙▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▟▙▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▟
 ▐enter▌ transcribe  ▐tab▌ pick graph  ▐v▌ its view  ▐l▌ look  ▐h▌ history  ▐q▌ quit
```

## Two ways to run it

The same wrat, with two faces. They share one engine room, one settings file and one history, so you can use either, or both.

**In your terminal** (`wrat`). The original: one 3.7 MB binary, twelve visualizers drawn in terminal cells, everything on the keyboard. This is what the rest of this page describes.

**As an app** (`Wrat.app`). No terminal at all: an item in your menu bar, and a small capsule that floats above whatever you're doing while you talk. It never takes focus, so the app you're dictating into stays the app you're typing in, and the text is pasted straight there. Shortcuts are recorded natively, so anything goes: ⌘ combinations, a bare ⌃⇧, or F18 on its own. Built on [Rune](https://github.com/anomalyco/rune).

<p align="center">
  <img src="docs/shots/capsule-states.png" width="560" alt="the capsule: six views, and what it says when it's done">
</p>
<p align="center">
  <img src="docs/shots/window-home-dark.png" width="400" alt="the main window">
  <img src="docs/shots/window-look-dark.png" width="400" alt="the look page">
</p>

```sh
cd app && ./bundle.sh --install    # builds Wrat.app into ~/Applications
```

The app needs a newer Rust than the terminal build (`rustup` fetches it by itself, from `app/rust-toolchain.toml`) and a few minutes for its first build. It is about 22 MB and uses about 100 MB of memory, against 3.7 MB and 8 MB for the terminal one: that is the price of a GPU-drawn window. macOS is where it has been run; Windows and Linux are written for but not yet tested.

If the terminal's hotkey daemon is running, it stays in charge of the keys and hands each press to the app while the app is open, so the two never both answer.

## Why wrat?

Tools like [Wispr Flow](https://wisprflow.ai) showed how good dictation can be: you ramble, and clean writing comes out. But your voice goes through someone's cloud, on a monthly subscription, behind an account.

wrat does the same job differently:

- **Yours.** Everything can run on your machine, with no account and nothing leaving your computer. Cloud engines are there if you want them, using your own API key.
- **Free.** MIT licensed. You pay for nothing, or just pennies to whichever cloud provider you pick.
- **Open.** You choose the speech model, the clean-up model and the instructions, and you can read every line.
- **Fun.** Twelve live visualizers, five color themes, and a little animation each time your words land.

## How it compares

This is what Wispr Flow promises on [its features page](https://wisprflow.ai/features), and how wrat handles each one. (wrat isn't affiliated with Wispr; this is here to help you choose.)

| Wispr Flow promises | wrat |
|---|---|
| Speak into any app | Global hotkey, optional auto-paste back into the app you were in |
| Remove fillers | Instant on-device filter for um/uh, no AI needed; the AI rewrite catches the rest |
| Backtrack ("at two, actually three") | Yes, in the AI rewrite |
| Numbered lists from speech | Yes, in the AI rewrite |
| Auto punctuation, spoken punctuation | Yes: the speech models punctuate, the rewrite handles "comma", "new line" |
| Dictionary | A plain text file: hints for the speech model, plus `heard -> written` fixes |
| Snippets | Say a cue, get saved text word for word |
| Styles, by app | Six styles, plus your own instructions, pickable per app |
| Whisper | Quiet takes are lifted automatically before transcription |
| 100+ languages | Whisper auto-detects about 100; Parakeet v3 covers 25 European languages |
| Syntax awareness, dev jargon | The `code` style, plus your dictionary |
| Edit by voice | Voice commands: select text, say "make this shorter" |
| On-device models | Yes, for speech *and* clean-up |
| Bring your own model or API key | Yes |
| System audio: transcribe a call or a video | Yes, including mic + system at once, shown as two graphs |

What wrat doesn't have: phone apps, cross-device sync, team dictionaries, usage dashboards, automatic learning from your corrections, or the notetaker. If you need those, Wispr Flow is genuinely good.

## Install

On macOS or Linux, the one-liner grabs a release binary (or builds with [Rust](https://rustup.rs) if there isn't one for your machine) and offers what's optional:

```sh
curl -fsSL https://raw.githubusercontent.com/ekmekswiss/wrat/main/install.sh | sh
```

Or with cargo directly:

```sh
cargo install --git https://github.com/ekmekswiss/wrat wrat
```

Linux builds need the ALSA headers (`libasound2-dev` on Debian/Ubuntu, `alsa-lib` on Arch).

Then run `wrat`. A short intro walks you through it: pick an engine and a model, test your mic, choose your look, set a hotkey. Rerun it any time with `wrat setup`.

Want it in Spotlight, your app menu or the Start menu, with its icon?

```sh
wrat app install
```

## Using it

1. **Tap your hotkey anywhere.** The window appears, already recording.
2. **Talk.** Watch your voice move.
3. **Tap again.** The text is on your clipboard, with a little animation to say so. The window stays where and how big you left it, and the next tap starts a new take.

Or **hold** the hotkey instead: it records exactly as long as you hold it, and transcribes on release.

Drop an audio or video file on the window, or run `wrat talk.mp4`, and it transcribes that instead. Long recordings are fine; nothing is held in memory and there's no length limit.

## Make it yours

Press `l` for **your look**. It's also part of the intro, and in settings. You see the real screen as a live preview, and every change shows up immediately, so you can just try things.

| | |
|---|---|
| **style** | a starting point: `cockpit` shows everything, `clean`, `stage`, or `zen`, which is only the graph |
| **view** | waterfall, ridge, bars, rings, duo, lissa, matrix, swarm, flame, plasma, warp, scope |
| **system view** | a separate view for the second graph when recording mic + system |
| **colors** | magma, aurora, synthwave, ember, ice |
| **clock** | big pixel digits, one small line, or none |
| **level meter** | the strip that jumps with your voice, on or off |
| **info line, key hints** | hide them for a cleaner screen; the keys still work |
| **two sources** | mic and system side by side, stacked, or automatic |
| **done animation** | rings, kaleido, bloom, ripple, spiral, or a different one each time; `p` plays it |
| **surprise me** | a new view and new colors for every take (picking a view or colors yourself turns it off) |
| **smoothness** | 30, 20 or 15 fps, gentler on your GPU |

## Clean-up: from rambling to writing

Settings, then **clean-up**. It's all optional, and `t` tries your setup on a sample sentence so you can see the result right there.

> *"um so the the meeting is on tuesday at two actually no at three and we need to uh bring first the slides second the budget and third the contract comma ok what time do you think works"*
>
> **The meeting is on Tuesday at three. We need to bring the slides, the budget, and the contract. What time do you think works?**

That's a real result from a small model (`gemma4:e2b`) running on a laptop, in about 3 seconds.

**Where the rewrite runs** is up to you:

| | backend | setup |
|---|---|---|
| on your machine | **Ollama** | [install it](https://ollama.com), `ollama pull gemma3:4b` (any model works) |
| on your machine | **MLX** (Apple Silicon) | `uv tool install mlx-lm` |
| on your machine | **Any local server** | LM Studio, llama-server, anything OpenAI-compatible |
| cloud | **Groq, OpenAI, Mistral, Fireworks** | your API key; the text goes to that provider |

wrat lists the models your backend actually has, so you just pick one.

**How it should sound.** Pick a style: `clean`, `casual`, `formal`, `email`, `notes` or `code`. Then add your own **instructions** in plain words, like *"British spelling"* or *"always answer my emails in German"*.

**Your words.** Three plain text files you can edit, and settings opens them for you:

```text
dictionary.txt     Supabase                   a hint for the speech model
                   rat tui -> ratatui         always fixed afterwards

snippets.txt       my calendar link => https://cal.com/you
                   sign off => Thanks,\nEge

app-styles.txt     com.tinyspeck.slackmacgap = casual
                   com.apple.mail = email
```

**Voice commands.** Bind the *cmd hotkey*, select text in any app, hold the key and say *"make this shorter"* or *"translate to German"*. The selection gets replaced.

**Auto paste.** Turn it on and the text goes straight into the app you were in. On macOS that needs Accessibility for your terminal, and Linux needs `xdotool` (X11) or `wtype` (Wayland). Without those it's simply on your clipboard.

Clean-up never costs you your words: if a model fails, you get the plain transcript and a note saying why. And `u` on the result screen swaps between the cleaned-up text and exactly what you said.

## Recording your computer's audio

Settings, then **record**: microphone, desktop audio, or both. Or bind the separate *sys* and *mix* hotkeys, which pin the source for that one take whatever the default is.

When you record both you get **two graphs**, labelled `mic` and `system`, each with its own level and its own view. `tab` or a click picks one, and `v` changes its view.

It works out of the box, with nothing to route:

| | how | you do |
|---|---|---|
| **macOS 14.2+** | a built-in system-wide audio tap, through a tiny helper app | click **Allow** once for *Wrat Audio* |
| **Windows** | WASAPI loopback | nothing |
| **Linux** | the PulseAudio/PipeWire monitor, via `parec`, `pw-cat` or `ffmpeg` | have one of those installed (most desktops do) |
| **older macOS** | [BlackHole](https://existential.audio/blackhole/), which the installer offers | route your output through it |

You keep hearing everything as usual while it records.

Something off? This listens for a few seconds and tells you plainly what it hears:

```sh
wrat audio-check
```

If it stays silent on a Mac, check System Settings, Privacy & Security, **System Audio Recording**, *Wrat Audio*. (macOS doesn't report an error here, it just hands over silence, and that's why wrat has its own helper app.)

Got an unusual setup? Set `WRAT_SYSTEM_CMD` to any command that writes `f32le` mono 16 kHz to stdout.

## Speech engines

Pick what fits; you can change any time in settings.

| | engine | good for | install |
|---|---|---|---|
| local | **Parakeet** | fastest on Apple Silicon | `uv tool install parakeet-mlx` |
| local | **MLX Whisper** | Apple Silicon, any language | `uv tool install mlx-whisper` |
| local | **whisper.cpp** | any computer | `brew install whisper-cpp` |
| cloud | **Groq, OpenAI, Mistral, Fireworks, ElevenLabs, Deepgram** | no setup, weak laptops | your API key |

whisper.cpp models download in the app, with a progress bar. The MLX engines fetch theirs on first use. The intro looks at your machine and tells you honestly whether local will be happy there.

## Hotkeys

Set them in settings or the intro. Press a combo with a key, or hold two modifiers together (like **ctrl+shift**) and let go.

| hotkey | records |
|---|---|
| main | whatever the *record* setting says |
| sys | system audio, for this take |
| mix | mic + system, for this take |
| cmd | a voice command on the selected text |

Modifier-only combos work on macOS, Windows and X11. Wayland doesn't let apps listen globally, so `wrat setup` writes a binding for your compositor instead.

## Keys in the app

| key | does |
|---|---|
| `enter` / `space` | stop and transcribe |
| `v` | next view (`tab` picks the graph when there are two) |
| `l` | your look |
| `t` | next colors |
| `h` | history: past transcripts, `enter` copies again |
| `s` | settings |
| `r` | record again |
| `u` | on the result: swap cleaned-up and original text |
| `g` | macOS: open the system-audio permission page |
| `q` / `esc` | quit |

The mouse works too: hover, click, scroll to change colors, right-click settings for a dropdown.

## Privacy

Using on-device engines, nothing leaves your machine. There's no telemetry, no account and no server of ours; wrat doesn't even have one. With a cloud engine or cloud clean-up, your audio or text goes only to the provider you chose, with your key.

Your files stay in `~/Library/Application Support/wrat/` on macOS, `~/.local/share/wrat/` and `~/.config/wrat/` on Linux: settings (readable only by you), an optional folder of kept recordings, and your history in `history.jsonl`.

## Where it runs

**macOS** is where wrat is developed and used every day. **Linux** and **Windows** builds are type-checked against each platform, but they get far less real-world use, so please [open an issue](https://github.com/ekmekswiss/wrat/issues) if something misbehaves.

## Under the hood

Rust throughout. `wrat-core` does the work: `cpal` for audio, `realfft` for the spectrum, `ureq` for network calls, no async runtime. The terminal app adds [ratatui](https://ratatui.rs) and nothing else: no GUI toolkit, no image library. The native app adds Rune. The icon is drawn from geometry and the PNG encoder is about 50 lines.

[ARCHITECTURE.md](ARCHITECTURE.md) has the module map, why each dependency is there, and the platform quirks that took the longest to figure out.

## License

MIT. Have fun with it.
