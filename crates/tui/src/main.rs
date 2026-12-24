mod app;
mod file_cmd;
mod history_cmd;
mod meeting_cmd;
mod ui;
mod update_cmd;

// The engine room lives in wrat-core; re-exported here so every `crate::audio`
// style path in the UI keeps reading the way it always has.
#[cfg(not(target_os = "macos"))]
pub(crate) use wrat_core::desktop_entry;
pub(crate) use wrat_core::{
    audio, clipboard, config, daemon, dsp, engine, history, hotkeys, media, onboard, paste, polish,
    scene, service,
};
#[cfg(target_os = "macos")]
pub(crate) use wrat_core::{macapp, systap};

use std::process::exit;

const HELP: &str = "\
wrat, record, watch your voice, get text

USAGE:
  wrat [OPTIONS] [FILES…]

Pass audio/video files (mp3, opus, mp4, mkv, …) to transcribe them instead of
recording, or drag files onto a running wrat window. Files are converted
automatically when the engine can't take the format directly. With --srt and
the like they are written to a file with their times instead.

Launches straight into recording. Press Enter to stop and transcribe;
the transcript lands in your clipboard (and on stdout when you quit).
First launch opens a guided setup; rerun it anytime with `wrat setup`.

COMMANDS:
  setup                guided onboarding: engine, model, mic, global hotkey
  history [QUERY]      search what you have said (also: search); without a
                       query, the newest 20. --copy N, --json, more with
                       `wrat history --help`
  note                 record one take into your notes file (a Markdown file,
                       set in settings) instead of the clipboard
  meeting              record you and the others apart until you finish it,
                       then write one Markdown file with who said what
                       --finish  write up meetings that were cut short
                       --list    the ones written so far
  paste-last           paste the last transcript into the app in front, for a
                       shortcut of your own
  daemon               run the global-hotkey listener (setup installs it
                       as a login service; you rarely run this by hand)
  audio-check [SECS]   listen to system audio and say what came through
  service install      start the daemon at every login
  service uninstall    remove the login service
  service restart      restart the daemon (after changing the hotkey)
  app install          add wrat to Spotlight / your app menu / the Start menu,
                       with its icon (separate from the hotkey)
  app uninstall        remove it
  update               install the newest wrat (--check: only look)

FILES WITH TIMES (wrat film.mp4 --srt):
      --srt, --vtt     subtitles
      --md             Markdown, each paragraph with its time
      --txt            plain text
      --out <PATH>     where to; without it, beside the media file. A name
                       that is taken gets a number, nothing is overwritten

OPTIONS:
  -q, --quick          exit automatically right after the transcript is copied
      --engine <ID>    transcription engine: parakeet | mlx | whispercpp | groq | …
      --model <ID>     model for the chosen engine (see settings screen)
      --device <NAME>  input device name (see --list-devices)
      --lang <CODE>    language code (e.g. en) or 'auto'
      --list-devices   print available input devices and exit
  -h, --help           show this help
  -V, --version        show version

KEYS (in the app):
  Enter / Space  stop recording and transcribe
  v              change the view (tab picks which graph when there are two)
  l              your look: pick what the screen shows, with a live preview
  s              settings (engine, model, microphone, options)
  r              record again (from the result screen)
  t              next colour theme (terminal follows your terminal's own)
  ?              every key of the current screen
  q / Esc        quit
";

fn main() {
    let mut quick = false;
    let mut hotkey = false;
    let mut setup = false;
    let mut note = false;
    let mut meeting = false;
    let mut meeting_job: Option<fn(&config::Config) -> i32> = None;
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    let mut timed: Option<wrat_core::segments::Format> = None;
    let mut out: Option<std::path::PathBuf> = None;
    let mut engine_o: Option<String> = None;
    let mut model_o: Option<String> = None;
    let mut device_o: Option<String> = None;
    let mut lang_o: Option<String> = None;

    // `wrat history …` / `wrat search …`: its own options, then done.
    let all: Vec<String> = std::env::args().skip(1).collect();
    if matches!(all.first().map(String::as_str), Some("history" | "search")) {
        exit(history_cmd::run(all[1..].to_vec()));
    }
    if all.first().map(String::as_str) == Some("update") {
        exit(update_cmd::run(all[1..].to_vec()));
    }

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return;
            }
            "-V" | "--version" => {
                println!("wrat {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--list-devices" => {
                match audio::list_devices() {
                    Ok(devices) => {
                        for d in devices {
                            println!("{d}");
                        }
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        exit(1);
                    }
                }
                return;
            }
            #[cfg(target_os = "macos")]
            // The macOS helper app's entry point (see systap.rs).
            "audio-helper" => {
                let fifo = args.next().unwrap_or_default();
                let parent = args.next().and_then(|p| p.parse().ok()).unwrap_or(0);
                if let Err(e) = systap::run_helper(&fifo, parent) {
                    eprintln!("wrat-audio: {e}");
                    exit(1);
                }
                return;
            }
            "audio-check" => {
                let seconds = args.next().and_then(|s| s.parse().ok()).unwrap_or(8);
                if let Err(e) = audio::check_system(seconds) {
                    eprintln!("{e}");
                    exit(1);
                }
                return;
            }
            "setup" | "--setup" => setup = true,
            "note" => note = true,
            "meeting" => meeting = true,
            "--finish" if meeting => meeting_job = Some(meeting_cmd::finish),
            "--list" if meeting => meeting_job = Some(meeting_cmd::list),
            "paste-last" => {
                let keep = config::Config::load().keep_clipboard;
                if let Err(e) = paste::paste_last(keep) {
                    eprintln!("wrat: {e}");
                    exit(1);
                }
                // Without a clipboard tool the text is served from here, and
                // the app has yet to come and get it.
                #[cfg(target_os = "linux")]
                std::thread::sleep(std::time::Duration::from_millis(500));
                return;
            }
            // Undocumented: print what the daemon would run on a hotkey press
            // (also regenerates the Terminal launch script). Debugging aid.
            "--print-launch-command" => {
                println!("{}", onboard::launch_command());
                return;
            }
            "daemon" => {
                if let Err(e) = daemon::run() {
                    eprintln!("wrat daemon: {e}");
                    exit(1);
                }
                return;
            }
            "service" => {
                let action = args.next().unwrap_or_default();
                let result = match action.as_str() {
                    "install" => service::install(),
                    "uninstall" => service::uninstall(),
                    "restart" => service::restart(),
                    other => Err(format!(
                        "unknown service action '{other}' (install|uninstall|restart)"
                    )),
                };
                match result {
                    Ok(msg) => println!("{msg}"),
                    Err(e) => {
                        eprintln!("wrat service: {e}");
                        exit(1);
                    }
                }
                return;
            }
            "app" => {
                let action = args.next().unwrap_or_default();
                #[cfg(not(target_os = "macos"))]
                use desktop_entry as target;
                #[cfg(target_os = "macos")]
                use macapp as target;
                let result = match action.as_str() {
                    "install" => target::install(),
                    "uninstall" => target::uninstall(),
                    other => Err(format!("unknown app action '{other}' (install|uninstall)")),
                };
                match result {
                    Ok(msg) => println!("{msg}"),
                    Err(e) => {
                        eprintln!("wrat app: {e}");
                        exit(1);
                    }
                }
                return;
            }
            "-q" | "--quick" => quick = true,
            "--hotkey" => hotkey = true,
            "--srt" | "--vtt" | "--md" | "--txt" => {
                timed = wrat_core::segments::Format::from_ext(&a[2..])
            }
            "--out" => match args.next() {
                Some(path) => out = Some(path.into()),
                None => {
                    eprintln!("--out needs a path");
                    exit(2);
                }
            },
            "--engine" => engine_o = args.next(),
            "--model" => model_o = args.next(),
            "--device" => device_o = args.next(),
            "--lang" => lang_o = args.next(),
            other => {
                // Bare media file paths transcribe directly (wrat talk.mp4).
                let path = std::path::PathBuf::from(other);
                if path.is_file() && media::is_media(&path) {
                    files.push(path);
                } else {
                    eprintln!("unknown argument: {other}\n\n{HELP}");
                    exit(2);
                }
            }
        }
    }

    let press = match (note, meeting) {
        (true, _) => Some(hotkeys::NOTE),
        (_, true) => Some(hotkeys::MEETING),
        _ => None,
    };
    if hotkey && daemon::hand_over(press) {
        return;
    }

    let mut cfg = config::Config::load();
    let overridden =
        engine_o.is_some() || model_o.is_some() || device_o.is_some() || lang_o.is_some();
    if let Some(e) = engine_o {
        cfg.engine = e;
    }
    if let Some(m) = model_o {
        let engine = cfg.engine.clone();
        cfg.models.insert(engine, m);
    }
    if let Some(d) = device_o {
        cfg.device = Some(d);
    }
    if let Some(l) = lang_o {
        cfg.language = if l == "auto" { None } else { Some(l) };
    }
    // Flags are for this run. Without this, the next unrelated save (changing
    // the view, say) wrote `--engine x` into the config for good.
    cfg.rebase();

    if let Some(job) = meeting_job {
        exit(job(&cfg));
    }
    if timed.is_some() || out.is_some() {
        match file_cmd::format(timed, out.as_ref()) {
            Ok(format) => exit(file_cmd::run(&cfg, files, format, out)),
            Err(e) => {
                eprintln!("wrat: {e}");
                exit(2);
            }
        }
    }

    // First run (no config yet) gets the guided setup, unless launched via
    // the hotkey or --quick where a wizard would be unexpected.
    let first_run = config::Config::path().map(|p| !p.exists()).unwrap_or(false);
    let run_setup = setup || (first_run && !quick && !hotkey && !note && !meeting);

    let update_notice = update_cmd::start(&cfg);

    let mut terminal = ratatui::init();
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::EnableMouseCapture,
        crossterm::event::EnableBracketedPaste
    );
    // A console that Windows opened for us is titled with the program's path.
    #[cfg(windows)]
    let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::SetTitle("wrat"));
    // One note and out: there is nothing left to do in the window.
    let mut application = app::App::new(cfg, quick || note, run_setup, meeting);
    if note {
        application.take_note();
    }
    if hotkey {
        application.enable_hotkey_mode();
    }
    if overridden {
        application.pin_config();
    }
    application.queue_files(files);
    let outcome = application.run(&mut terminal);
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::DisableMouseCapture,
        crossterm::event::DisableBracketedPaste
    );
    ratatui::restore();
    if let Some(line) = application.meeting_left() {
        eprintln!("{line}");
    }
    drop(application);
    if let Some(line) = update_cmd::notice(update_notice) {
        eprintln!("{line}");
    }

    match outcome {
        Ok(Some(text)) => println!("{text}"),
        Ok(None) => {}
        Err(e) => {
            eprintln!("wrat: {e}");
            exit(1);
        }
    }
}
