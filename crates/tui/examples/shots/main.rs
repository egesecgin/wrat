//! Screenshots of every screen, with invented data, as SVG and PNG.
//!
//!     cargo run -p wrat --example shots -- <out dir> [--size 110x32] [--no-png]
//!         [--only record,theme-]   (screens whose names start with these)
//!         [--take N]  (also a whole take as frames, every Nth of 30 a second)
//!
//! Writes `<screen>.svg` (bare cells) and `<screen>.framed.svg` (in a window
//! frame), plus a 2x PNG of each through `rsvg-convert` when it is installed.
//! Every screen is drawn in the default theme, and the record screen in every
//! theme (the nine palettes, custom colours and "follow the app" included).
//! `readme-*` and `wall-*` are the README's windows, at sizes of their own;
//! `--take` writes `frames/NNNN.framed.svg` (and PNGs) for its animation.
//! Nothing reads the real settings, history or devices: HOME points at a
//! throwaway folder for the whole run.
#![allow(dead_code, unused_imports)]

// The terminal app is a binary crate; its modules are compiled in here as
// they are there.
#[path = "../../src/app.rs"]
mod app;
mod readme;
mod svg;
#[path = "../../src/ui/mod.rs"]
mod ui;

#[cfg(not(target_os = "macos"))]
pub(crate) use wrat_core::desktop_entry;
pub(crate) use wrat_core::{
    audio, clipboard, config, daemon, dsp, engine, history, hotkeys, media, onboard, paste, polish,
    scene, service,
};
#[cfg(target_os = "macos")]
pub(crate) use wrat_core::{macapp, systap};

use app::demo;
use app::meeting::Phase;
use app::{App, VizMode};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let mut out: Option<PathBuf> = None;
    let (mut w, mut h) = (110u16, 32u16);
    let mut png = true;
    let mut only: Vec<String> = Vec::new();
    let mut take: Option<usize> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--size" => {
                let size = args.next().unwrap_or_default();
                let (a, b) = size.split_once('x').expect("--size WxH");
                w = a.parse().expect("width");
                h = b.parse().expect("height");
            }
            "--no-png" => png = false,
            "--take" => {
                let every = args.next().and_then(|n| n.parse().ok());
                take = Some(every.filter(|n| *n > 0).expect("--take N"));
            }
            "--only" => only.extend(
                args.next()
                    .unwrap_or_default()
                    .split(',')
                    .map(str::to_string),
            ),
            dir => out = Some(PathBuf::from(dir)),
        }
    }
    let out = out.unwrap_or_else(|| PathBuf::from("target/shots"));
    std::fs::create_dir_all(&out).expect("create the output folder");

    // Whatever the screens touch on disk, it is not the user's.
    let home = std::env::temp_dir().join(format!("wrat-shots-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("WRAT_HOME", &home);
    std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
    std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));

    let png = png
        && Command::new("rsvg-convert")
            .arg("--version")
            .output()
            .is_ok();
    let shots: Vec<(String, Box<dyn Fn() -> App>)> = vec![
        (
            "record".into(),
            Box::new(|| demo::recording("terminal", VizMode::Waterfall)),
        ),
        (
            "record-both".into(),
            Box::new(|| demo::recording_both("terminal")),
        ),
        (
            "record-locked".into(),
            Box::new(|| demo::recording_locked("terminal")),
        ),
        (
            "record-bars".into(),
            Box::new(|| demo::recording("terminal", VizMode::Bars)),
        ),
        (
            "record-scope".into(),
            Box::new(|| demo::recording("terminal", VizMode::Scope)),
        ),
        (
            "transcribing".into(),
            Box::new(|| demo::transcribing("terminal")),
        ),
        (
            "meeting".into(),
            Box::new(|| demo::meeting("terminal", Phase::Recording)),
        ),
        (
            "meeting-levels".into(),
            Box::new(|| demo::meeting_levels("terminal")),
        ),
        (
            "meeting-writing".into(),
            Box::new(|| demo::meeting("terminal", Phase::Writing)),
        ),
        (
            "meeting-done".into(),
            Box::new(|| demo::meeting("terminal", Phase::Done)),
        ),
        ("result".into(), Box::new(|| demo::result("terminal"))),
        ("tucked".into(), Box::new(|| demo::tucked("terminal"))),
        ("history".into(), Box::new(|| demo::history("terminal", ""))),
        (
            "history-rewrite".into(),
            Box::new(|| demo::history_rewrite("terminal")),
        ),
        (
            "history-search".into(),
            Box::new(|| demo::history("terminal", "slides")),
        ),
        (
            "settings".into(),
            Box::new(|| demo::settings_screen("terminal")),
        ),
        (
            "settings-models".into(),
            Box::new(|| demo::settings_models("terminal")),
        ),
        (
            "settings-lock".into(),
            Box::new(|| demo::settings_lock("terminal")),
        ),
        ("look".into(), Box::new(|| demo::look("terminal"))),
        ("clean-up".into(), Box::new(|| demo::polish("terminal"))),
        (
            "clean-up-dictionary".into(),
            Box::new(|| demo::polish_dictionary("terminal")),
        ),
        (
            "clean-up-replacements".into(),
            Box::new(|| demo::polish_replacements("terminal")),
        ),
        (
            "clean-up-apps".into(),
            Box::new(|| demo::polish_apps("terminal")),
        ),
        (
            "setup-start".into(),
            Box::new(|| demo::setup("terminal", onboard::Step::Welcome)),
        ),
        (
            "setup-engine".into(),
            Box::new(|| demo::setup("terminal", onboard::Step::Engine)),
        ),
        (
            "setup-model".into(),
            Box::new(|| demo::setup_models("terminal")),
        ),
        (
            "setup-mic".into(),
            Box::new(|| demo::setup("terminal", onboard::Step::Mic)),
        ),
        ("help".into(), Box::new(|| demo::help("terminal"))),
    ];
    let mut shots = shots;
    // Every theme: the terminal's own colours, the nine palettes, custom
    // colours made in the app, following the app, and the two of its own.
    for name in ui::theme::CHOICES {
        shots.push((
            format!("theme-{name}"),
            Box::new(move || demo::recording_custom(name, VizMode::Waterfall)),
        ));
    }
    let wanted = |name: &str| only.is_empty() || only.iter().any(|o| name.starts_with(o.as_str()));
    let sized = shots.into_iter().map(|(name, make)| (name, w, h, make));
    for (name, w, h, make) in sized.chain(readme::shots()) {
        if !wanted(&name) {
            continue;
        }
        let mut app = make();
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        // A second of drawing first: what builds up as it is drawn (flame,
        // the done animation) gets going. The wall's windows have had it.
        for _ in 0..if name.starts_with("wall-") { 1 } else { 30 } {
            term.draw(|f| ui::draw(f, &mut app)).unwrap();
        }
        save(&out, &name, &term, &app, &[false, true], png);
        println!("{name}");
    }
    if let Some(every) = take {
        let dir = out.join("frames");
        std::fs::create_dir_all(&dir).unwrap();
        let mut term = Terminal::new(TestBackend::new(readme::TAKE.0, readme::TAKE.1)).unwrap();
        let mut i = 0usize;
        readme::take(|app| {
            term.draw(|f| ui::draw(f, app)).unwrap();
            if i.is_multiple_of(every) {
                save(&dir, &format!("{i:04}"), &term, app, &[true], png);
            }
            i += 1;
        });
        println!("frames in {}", dir.display());
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// Write what `term` shows as `<name>.svg` and/or `<name>.framed.svg`, and a
/// PNG of each when `png`.
fn save(
    out: &Path,
    name: &str,
    term: &Terminal<TestBackend>,
    app: &App,
    kinds: &[bool],
    png: bool,
) {
    let buf = term.backend().buffer();
    let (bg, fg) = colours(&app.theme());
    for &framed in kinds {
        let opts = svg::Opts {
            frame: framed,
            title: "wrat",
            bg,
            fg,
            ansi: svg::ANSI_DARK,
        };
        let file = out.join(format!("{name}{}.svg", if framed { ".framed" } else { "" }));
        std::fs::write(&file, svg::render(buf, &opts)).unwrap();
        if png {
            to_png(&file);
        }
    }
}

/// The window colours a theme stands on; the terminal theme gets the dark
/// scheme of `svg::ANSI_DARK`.
fn colours(t: &ui::theme::Theme) -> ([u8; 3], [u8; 3]) {
    use ratatui::style::Color;
    let c = |c: Color, d: [u8; 3]| match c {
        Color::Rgb(r, g, b) => [r, g, b],
        _ => d,
    };
    (c(t.bg, [0x15, 0x17, 0x1c]), c(t.fg, [0xd5, 0xd8, 0xde]))
}

fn to_png(svg: &Path) {
    let png = svg.with_extension("png");
    let ok = Command::new("rsvg-convert")
        .args(["-z", "2", "-o"])
        .arg(&png)
        .arg(svg)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        eprintln!("rsvg-convert failed on {}", svg.display());
    }
}
