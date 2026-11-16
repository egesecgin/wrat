//! wrat, without the terminal: a menu-bar item, a floating capsule, and a
//! window for everything else. The recording, the engines, the clean-up and
//! the hotkeys are wrat-core, the same code the terminal app runs.

mod capsule;
mod session;
mod studio;
mod tray;
mod viz;

use capsule::Capsule;
use rune::{Align, App, AppSpec, ConfiguredOverlay, DisplayTarget, LiveText, OverlayInput, OverlayPlacement, Pixels, ScreenEdge};
use session::{capsule_size, Cmd, Outputs, Phase, Status};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use studio::Studio;
use wrat_core::config::{Config, Desk};
use wrat_core::onboard::Combo;

/// Where the capsule goes for a look.
fn placement(desk: &Desk) -> OverlayPlacement {
    let (edge, margin) = match desk.edge.as_str() {
        // Clear of the Dock at the bottom, of the menu bar and notch on top.
        "bottom" => (ScreenEdge::Bottom, 96.0),
        _ => (ScreenEdge::Top, 46.0),
    };
    let (align, inset) = match desk.align.as_str() {
        "left" => (Align::Start, 24.0),
        "right" => (Align::End, 24.0),
        _ => (Align::Center, 0.0),
    };
    OverlayPlacement::Edge { edge, margin, align, inset }
}

fn hint(cfg: &Config) -> String {
    cfg.hotkey.as_deref().and_then(Combo::parse).map(|c| capsule::pretty(&c)).unwrap_or_default()
}

/// What the two halves that decide the capsule's visibility both need to know.
struct Shown {
    desk: Desk,
    active: bool,
    visible: bool,
}

fn run() {
    let cfg = Config::load();
    let first_run = Config::path().map(|p| !p.exists()).unwrap_or(false) || cfg.hotkeys().is_empty();
    let (tx, rx) = mpsc::channel::<Cmd>();
    let (stage, graph, clock) = (Pixels::new(), Pixels::new(), LiveText::new("0:00"));

    let spec = AppSpec::<Studio> {
        min_size: Some((720.0, 520.0)),
        on_key: Some(studio::on_key),
        poll: Some(studio::poll),
        ..AppSpec::new("wrat", (800.0, 620.0), || unreachable!("the app supplies its own first state"), studio::view)
    };
    let (init_cfg, init_stage, init_clock) = (cfg.clone(), stage.clone(), clock.clone());
    let mut app = App::new(spec)
        .init(move || Studio::new(init_cfg, init_stage, init_clock))
        .keep_running()
        .accessory()
        .standard_menus()
        .on_close(|s: &mut Studio, _| s.send(Cmd::Preview(false)))
        .on_reopen(|s: &mut Studio, _, _| {
            if let Some(open) = &s.open_main {
                open();
            }
            true
        });
    if !first_run {
        app = app.windowless();
    }
    let main = app.handle();

    let mut overlay_spec: ConfiguredOverlay<Capsule> =
        rune::OverlaySpec::new("wrat", capsule_size(&cfg.desk.size), capsule::view).options(rune::OverlayOptions {
            placement: Some(placement(&cfg.desk)),
            // Wherever you are looking: the display the pointer is on.
            display: DisplayTarget::UnderPointer,
            input: OverlayInput::All,
            ..Default::default()
        });
    overlay_spec.spec.interactive = true;
    let overlay = app.overlay(
        overlay_spec,
        Capsule {
            status: Status::default(),
            graph: graph.clone(),
            clock: clock.clone(),
            size: cfg.desk.size.clone(),
            theme: cfg.theme.clone(),
            idle_pill: cfg.desk.show == "always",
            hint: hint(&cfg),
            tx: Some(tx.clone()),
            open_main: None,
        },
    );

    let shown = Arc::new(Mutex::new(Shown { desk: cfg.desk.clone(), active: false, visible: false }));
    // One place decides whether the capsule is on screen: while a take is in
    // any state but idle, or always if you asked for the idle pill.
    let sync = {
        let (shown, overlay) = (shown.clone(), overlay.clone());
        move || {
            let Ok(mut s) = shown.lock() else { return };
            let want = s.active || s.desk.show == "always";
            if want != s.visible {
                s.visible = want;
                if want {
                    overlay.fade_in(Duration::from_millis(140));
                } else {
                    overlay.fade_out(Duration::from_millis(220));
                }
            }
        }
    };

    let open_main: Arc<dyn Fn() + Send + Sync> = {
        let (main, tx) = (main.clone(), tx.clone());
        Arc::new(move || {
            main.update(|s: &mut Studio, _| s.reload());
            main.open();
            let _ = tx.send(Cmd::Preview(true));
        })
    };

    // Settings changed in the window: restyle and re-place the capsule.
    let apply: Arc<dyn Fn(&Config) + Send + Sync> = {
        let (shown, overlay, sync) = (shown.clone(), overlay.clone(), sync.clone());
        Arc::new(move |cfg: &Config| {
            if let Ok(mut s) = shown.lock() {
                s.desk = cfg.desk.clone();
            }
            overlay.resize(capsule_size(&cfg.desk.size));
            overlay.set_placement(Some(placement(&cfg.desk)));
            let (size, theme, idle, hint) = (cfg.desk.size.clone(), cfg.theme.clone(), cfg.desk.show == "always", hint(cfg));
            overlay.update(move |c: &mut Capsule, _| {
                c.size = size;
                c.theme = theme;
                c.idle_pill = idle;
                c.hint = hint;
            });
            sync();
        })
    };

    session::spawn(
        rx,
        Outputs {
            publish: {
                let (main, overlay, shown, sync) = (main.clone(), overlay.clone(), shown.clone(), sync.clone());
                Box::new(move |status: Status| {
                    if let Ok(mut s) = shown.lock() {
                        s.active = status.phase != Phase::Idle;
                    }
                    let for_capsule = status.clone();
                    overlay.update(move |c: &mut Capsule, _| c.status = for_capsule);
                    main.update(move |s: &mut Studio, _| s.status = status);
                    sync();
                })
            },
            history_changed: {
                let main = main.clone();
                Box::new(move || main.update(|s: &mut Studio, _| s.reload()))
            },
            capsule: graph,
            stage,
            clock,
        },
    );

    // Everything that has to happen on the main thread once the loop runs:
    // the menu-bar item and the global hotkeys.
    {
        let (tx, open_main, apply, main_quit) = (tx.clone(), open_main.clone(), apply.clone(), main.clone());
        let hint = hint(&cfg);
        overlay.update({
            let open_main = open_main.clone();
            move |c: &mut Capsule, _| c.open_main = Some(open_main)
        });
        main.update(move |s: &mut Studio, _| {
            s.tx = Some(tx.clone());
            s.apply = Some(apply);
            s.open_main = Some(open_main.clone());
            s.listen();
            let menu_tx = tx.clone();
            match tray::install(&hint, move |pick| match pick {
                tray::Pick::Toggle => drop(menu_tx.send(Cmd::Toggle(None))),
                tray::Pick::System => drop(menu_tx.send(Cmd::Toggle(Some("desktop")))),
                tray::Pick::Both => drop(menu_tx.send(Cmd::Toggle(Some("both")))),
                tray::Pick::Open => open_main(),
                tray::Pick::Quit => {
                    wrat_core::daemon::clear_app();
                    let _ = menu_tx.send(Cmd::Quit);
                    main_quit.quit();
                }
            }) {
                Ok(item) => s.keep.push(item),
                Err(e) => eprintln!("wrat: no menu-bar item ({e})"),
            }
            if first_run {
                let _ = tx.send(Cmd::Preview(true));
            }
        });
    }
    sync();

    // Presses the terminal app's daemon heard on our behalf.
    wrat_core::daemon::mark_app();
    {
        let tx = tx.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(30));
            for fired in wrat_core::daemon::take_app_signals() {
                if tx.send(Cmd::Fired(fired)).is_err() {
                    return;
                }
            }
        });
    }

    // `WRAT_DEMO_TAKE=6`: the real app, with its windows and menu-bar item,
    // records system audio for that many seconds by itself, says on stderr
    // what happened, and quits. For checking a build without touching a key.
    if let Some(seconds) = std::env::var("WRAT_DEMO_TAKE").ok().and_then(|s| s.parse::<u64>().ok()) {
        let (tx, shown, overlay, main) = (tx.clone(), shown.clone(), overlay.clone(), main.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            let _ = tx.send(Cmd::Toggle(Some("desktop")));
            std::thread::sleep(Duration::from_secs(seconds));
            let visible = shown.lock().map(|s| s.visible).unwrap_or(false);
            eprintln!("demo: capsule {:?}, shown {visible}, failure {:?}", overlay.availability(), overlay.failure());
            let _ = tx.send(Cmd::Toggle(None));
            for _ in 0..600 {
                std::thread::sleep(Duration::from_millis(100));
                if !shown.lock().map(|s| s.active).unwrap_or(false) {
                    break;
                }
            }
            let (said_tx, said) = mpsc::channel();
            main.update(move |s: &mut Studio, _| {
                let _ = said_tx.send((s.status.last.clone(), s.status.warning.clone(), s.note.clone(), s.keep.len()));
            });
            if let Ok((last, warning, note, kept)) = said.recv_timeout(Duration::from_secs(5)) {
                eprintln!("demo: transcript {last:?}, warning {warning:?}, note {note:?}, menu-bar item {}", if kept > 0 { "installed" } else { "missing" });
            }
            let _ = tx.send(Cmd::Quit);
            main.quit();
        });
    }
    app.run();
    wrat_core::daemon::clear_app();
}

/// `wrat-app --check [seconds]`: one whole take with no window at all. Records
/// system audio for a few seconds, transcribes it with your engine and prints
/// every step, so "it does nothing" has somewhere to start. Also what the
/// end-to-end test drives.
fn check(seconds: u64) -> i32 {
    let (tx, rx) = mpsc::channel::<Cmd>();
    let (seen_tx, seen) = mpsc::channel::<Status>();
    session::spawn(
        rx,
        Outputs {
            publish: Box::new(move |status| drop(seen_tx.send(status))),
            history_changed: Box::new(|| {}),
            capsule: Pixels::new(),
            stage: Pixels::new(),
            clock: LiveText::new("0:00"),
        },
    );
    let _ = tx.send(Cmd::Toggle(Some("desktop")));
    let started = std::time::Instant::now();
    let mut stopped = false;
    loop {
        if !stopped && started.elapsed() >= Duration::from_secs(seconds) {
            stopped = true;
            let _ = tx.send(Cmd::Toggle(None));
        }
        let Ok(status) = seen.recv_timeout(Duration::from_millis(100)) else {
            if started.elapsed() > Duration::from_secs(seconds + 180) {
                eprintln!("gave up waiting");
                return 1;
            }
            continue;
        };
        match &status.phase {
            Phase::Recording => println!("recording from {} ({})", status.device, status.source),
            Phase::Transcribing { polishing } => println!("{}", if *polishing { "cleaning up" } else { "transcribing" }),
            Phase::Done { pasted } => {
                println!("done{}: {}", if *pasted { ", pasted" } else { ", on the clipboard" }, status.last.clone().unwrap_or_default());
                if let Some(w) = &status.warning {
                    println!("note: {w}");
                }
                return 0;
            }
            Phase::Failed(why) => {
                println!("failed: {why}");
                return 1;
            }
            Phase::Idle if stopped => {
                println!("nothing was recorded");
                return 1;
            }
            Phase::Idle => {}
        }
        if let Some(n) = &status.notice {
            println!("note: {n}");
        }
    }
}

// ── previews ────────────────────────────────────────────────────────────────

/// `WRAT_PREVIEW=capsule:recording:medium:wave:magma wrat-app --snap out.png`
/// draws one piece of the app on its own: for snapshots, and for looking at a
/// state without having to get the app into it. Reads no settings and opens
/// no microphone.
fn preview(what: &str) -> bool {
    let parts: Vec<&str> = what.split(':').collect();
    match parts.first().copied() {
        Some("capsule") => {
            let size = capsule_size(parts.get(2).copied().unwrap_or("medium"));
            rune::run(AppSpec::new("capsule", (size.0 + 28.0, size.1 + 28.0), preview_capsule, capsule::view));
            true
        }
        Some("studio") => {
            rune::run(AppSpec::new("wrat", (800.0, 620.0), preview_studio, studio::view));
            true
        }
        _ => false,
    }
}

fn preview_capsule() -> Capsule {
    let spec = std::env::var("WRAT_PREVIEW").unwrap_or_default();
    let mut parts = spec.split(':').skip(1);
    let phase = match parts.next().unwrap_or("recording") {
        "transcribing" => Phase::Transcribing { polishing: false },
        "polishing" => Phase::Transcribing { polishing: true },
        "copied" => Phase::Done { pasted: false },
        "pasted" => Phase::Done { pasted: true },
        "failed" => Phase::Failed("No speech detected.".into()),
        "idle" => Phase::Idle,
        _ => Phase::Recording,
    };
    let size = parts.next().unwrap_or("medium").to_string();
    let view = parts.next().unwrap_or("wave").to_string();
    let theme = parts.next().unwrap_or("magma").to_string();
    capsule::demo(phase, &size, &theme, &view)
}

/// `studio:<tab>:<appearance>:<view>:<theme>`, with made-up content.
fn preview_studio() -> Studio {
    let spec = std::env::var("WRAT_PREVIEW").unwrap_or_default();
    let parts: Vec<&str> = spec.split(':').collect();
    let get = |i: usize, default: &'static str| parts.get(i).copied().filter(|p| !p.is_empty()).unwrap_or(default).to_string();
    let mut cfg = Config::default();
    cfg.engine = "parakeet".into();
    cfg.hotkey = Some("ctrl+shift".into());
    cfg.hotkey_desktop = Some("ctrl+k".into());
    cfg.theme = get(4, "magma");
    cfg.desk.viz = get(3, "wave");
    cfg.desk.appearance = get(2, "dark");
    cfg.keep_recordings = true;
    cfg.auto_paste = true;
    let stage = Pixels::new();
    let (w, h) = ((session::STAGE.0 * 2.0) as usize, (session::STAGE.1 * 2.0) as usize);
    let signal = viz::demo_signal(2.6);
    stage.set(w as u32, h as u32, viz::render(&cfg.desk.viz, &signal, wrat_core::palette::by_name(&cfg.theme), w, h, 2.0));
    let mut s = Studio::new(cfg, stage, LiveText::new("0:07"));
    s.tab = match get(1, "home").as_str() {
        "history" => studio::Tab::History,
        "look" => studio::Tab::Look,
        "engine" => studio::Tab::Engine,
        "shortcuts" => studio::Tab::Shortcuts,
        "cleanup" => studio::Tab::Cleanup,
        _ => studio::Tab::Home,
    };
    // Never the real history in a picture: a few lines that show the shape.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let sample = |ago: u64, text: &str| wrat_core::history::Entry {
        text: text.to_string(),
        timestamp: now - ago,
        engine: "parakeet".into(),
        model: "tdt-0.6b-v3".into(),
        audio: None,
    };
    s.history = vec![
        sample(40, "The meeting is on Tuesday at three. We need to bring the slides, the budget, and the contract."),
        sample(900, "Can you push the release to Thursday? I want one more day on the audio tap before it goes out."),
        sample(7200, "Note to self: the capsule should follow the display the pointer is on."),
    ];
    s.usage = (523 << 20, 685);
    s.status.last = Some(s.history[0].text.clone());
    s.status.raw = Some("um so the the meeting is on tuesday at two actually no at three and we need to uh bring the slides the budget and the contract".into());
    s
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The system-audio helper is this same binary inside its own little app
    // bundle (see wrat-core's systap): this is its entry point.
    #[cfg(target_os = "macos")]
    if args.first().map(String::as_str) == Some("audio-helper") {
        let fifo = args.get(1).cloned().unwrap_or_default();
        let parent = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);
        if let Err(e) = wrat_core::systap::run_helper(&fifo, parent) {
            eprintln!("wrat-audio: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("wrat-app {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Used by bundle.sh: the app icon is drawn by wrat-core, not shipped.
    #[cfg(target_os = "macos")]
    if let Some(i) = args.iter().position(|a| a == "--write-icon") {
        let out = args.get(i + 1).cloned().unwrap_or_else(|| "AppIcon.icns".into());
        if let Err(e) = wrat_core::macapp::write_icon(std::path::Path::new(&out)) {
            eprintln!("wrat-app: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--check") {
        let seconds = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(6);
        std::process::exit(check(seconds));
    }
    if let Ok(what) = std::env::var("WRAT_PREVIEW") {
        if preview(&what) {
            return;
        }
    }
    // A second launch hands over to the first and leaves.
    if !rune::single_instance(session::BUNDLE_ID) {
        return;
    }
    run();
}
