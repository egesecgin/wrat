mod app;
mod audio;
mod branding;
mod clipboard;
mod config;
mod daemon;
mod dsp;
mod engine;
mod history;
#[cfg(target_os = "macos")]
mod macapp;
mod media;
mod onboard;
mod service;
mod ui;

use std::process::exit;

const HELP: &str = "\
wrat — record, watch your voice, get text

USAGE:
  wrat [OPTIONS] [FILES…]

Pass audio/video files (mp3, opus, mp4, mkv, …) to transcribe them instead of
recording — or drag files onto a running wrat window. Files are converted
automatically when the engine can't take the format directly.

Launches straight into recording. Press Enter to stop and transcribe;
the transcript lands in your clipboard (and on stdout when you quit).
First launch opens a guided setup; rerun it anytime with `wrat setup`.

COMMANDS:
  setup                guided onboarding: engine, model, mic, global hotkey
  daemon               run the global-hotkey listener (setup installs it
                       as a login service; you rarely run this by hand)
  service install      start the daemon at every login
  service uninstall    remove the login service
  service restart      restart the daemon (after changing the hotkey)
  app install          macOS only: add Wrat.app so Spotlight/Finder can
                       launch it directly (separate from the hotkey)
  app uninstall        macOS only: remove it

OPTIONS:
  -q, --quick          exit automatically right after the transcript is copied
      --engine <ID>    transcription engine: mlx | whispercpp | groq
      --model <ID>     model for the chosen engine (see settings screen)
      --device <NAME>  input device name (see --list-devices)
      --lang <CODE>    language code (e.g. en) or 'auto'
      --list-devices   print available input devices and exit
  -h, --help           show this help
  -V, --version        show version

KEYS (in the app):
  Enter / Space  stop recording and transcribe
  v              cycle visualizations (both / spectrogram / scope)
  s              settings (engine, model, microphone, options)
  r              record again (from the result screen)
  q / Esc        quit
";

fn main() {
    let mut quick = false;
    let mut hotkey = false;
    let mut setup = false;
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    let mut engine_o: Option<String> = None;
    let mut model_o: Option<String> = None;
    let mut device_o: Option<String> = None;
    let mut lang_o: Option<String> = None;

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
            "setup" | "--setup" => setup = true,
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
                    other => Err(format!("unknown service action '{other}' (install|uninstall|restart)")),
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
                #[cfg(target_os = "macos")]
                let result = match action.as_str() {
                    "install" => macapp::install(),
                    "uninstall" => macapp::uninstall(),
                    other => Err(format!("unknown app action '{other}' (install|uninstall)")),
                };
                #[cfg(not(target_os = "macos"))]
                let result: Result<String, String> =
                    Err(format!("wrat app {action} — only supported on macOS right now"));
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

    let mut cfg = config::Config::load();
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

    // First run (no config yet) gets the guided setup, unless launched via
    // the hotkey or --quick where a wizard would be unexpected.
    let first_run = config::Config::path().map(|p| !p.exists()).unwrap_or(false);
    let run_setup = setup || (first_run && !quick && !hotkey);

    let mut terminal = ratatui::init();
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::EnableMouseCapture,
        crossterm::event::EnableBracketedPaste
    );
    let mut application = app::App::new(cfg, quick, run_setup);
    if hotkey {
        application.enable_hotkey_mode();
    }
    application.queue_files(files);
    let outcome = application.run(&mut terminal);
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::DisableMouseCapture,
        crossterm::event::DisableBracketedPaste
    );
    ratatui::restore();

    match outcome {
        Ok(Some(text)) => println!("{text}"),
        Ok(None) => {}
        Err(e) => {
            eprintln!("wrat: {e}");
            exit(1);
        }
    }
}
