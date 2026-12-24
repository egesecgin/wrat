# Contributing to wrat

Thanks for looking. This repository holds `wrat-core`, the library that records, transcribes and pastes, and `wrat`, the terminal tool built on it. The Mac menu-bar app lives in [wrat-app](https://github.com/egesecgin/wrat-app) and depends on this repository by git.

By taking part you agree to the [code of conduct](CODE_OF_CONDUCT.md).

## Build

You need a recent stable Rust toolchain on macOS. Linux builds too, with `libasound2-dev` installed, and Windows with the Visual Studio C++ tools, CMake and LLVM (for libclang).

```sh
cargo build --workspace
cargo run -p wrat
```

## Test and lint

Tests write settings, so give them a home of their own:

```sh
HOME=$(mktemp -d) cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

On Linux and Windows the tests that convert audio need ffmpeg.

On Windows there is no `HOME` to move; set `WRAT_HOME` to a scratch folder instead.

To check Windows or Linux code from another system without a C++ cross compiler, leave whisper.cpp out: `cargo clippy --workspace --all-targets --no-default-features --target x86_64-pc-windows-gnu`.

CI runs the same three on macOS, Linux (x86_64 and arm64) and Windows for every pull request. It fails on unformatted code and on any clippy warning.

## How the two repositories relate

`wrat-app` pulls this repository as a git dependency on the `main` branch. A change to `wrat-core` reaches the app only after it lands here and the app's lockfile is updated. If your change alters the public API of `wrat-core`, say so in the pull request, so the app can follow.

## Commits and pull requests

Keep a change small and about one thing. Commit messages are plain lowercase sentences that describe behaviour, not files. Look at `git log` for the tone, for example:

```
whisper.cpp keeps its model loaded between takes and lets it go after five idle minutes
```

Add a line under Unreleased in `CHANGELOG.md` when people will notice the change. Open the pull request against `main`. Tests for new behaviour are welcome, and so are screenshots of anything visible.

## Good issues

A good bug report lets someone else see the same thing. Please give:

- the macOS version, your chip, the Wrat version, the engine and model, and how you installed it
- the steps, what you expected and what happened
- the smallest recording or text that shows it

Do not paste API keys or private transcripts. For security problems, follow [SECURITY.md](SECURITY.md) instead of opening an issue.

A good feature request says what you are trying to do and what you do today instead.
