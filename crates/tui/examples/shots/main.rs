//! Screenshots of every screen, with invented data, as SVG and PNG.
//!
//!     cargo run -p wrat --example shots -- <out dir> [--size 110x32] [--no-png]
//!         [--only record,theme-]   (screens whose names start with these)
//!
//! Writes `<screen>.svg` (bare cells) and `<screen>.framed.svg` (in a window
//! frame), plus a 2x PNG of each through `rsvg-convert` when it is installed.
//! Every screen is drawn in the default theme, the record screen in every
//! theme (the nine palettes, custom colours and "follow the app" included).
//! Nothing reads the real settings, history or devices: HOME points at a
//! throwaway folder for the whole run.
#![allow(dead_code, unused_imports)]

// The terminal app is a binary crate; its modules are compiled in here as
// they are there.
#[path = "../../src/app.rs"]
mod app;
mod svg;
#[path = "../../src/ui/mod.rs"]
mod ui;

#[cfg(not(target_os = "macos"))]
pub(crate) use wrat_core::desktop_entry;
pub(crate) use wrat_core::{
    audio, clipboard, config, daemon, dsp, engine, history, media, onboard, paste, polish, scene,
    service,
};
#[cfg(target_os = "macos")]
pub(crate) use wrat_core::{macapp, systap};

use app::demo;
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
        ("result".into(), Box::new(|| demo::result("terminal"))),
        ("tucked".into(), Box::new(|| demo::tucked("terminal"))),
        ("history".into(), Box::new(|| demo::history("terminal", ""))),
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
    // Two more views per theme family, for collages.
    for (name, view) in [
        ("synthwave", VizMode::Bars),
        ("aurora", VizMode::Ridge),
        ("ember", VizMode::Flame),
        ("ice", VizMode::Scope),
        ("magma", VizMode::Rings),
        ("moss", VizMode::Duo),
    ] {
        shots.push((
            format!("view-{}-{name}", view.name()),
            Box::new(move || demo::recording(name, view)),
        ));
    }
    for (name, make) in shots {
        if !only.is_empty() && !only.iter().any(|o| name.starts_with(o.as_str())) {
            continue;
        }
        let mut app = make();
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer().clone();
        let theme = app.theme();
        let (bg, fg) = colours(&theme);
        for framed in [false, true] {
            let opts = svg::Opts {
                frame: framed,
                title: "wrat",
                bg,
                fg,
                ansi: svg::ANSI_DARK,
            };
            let file = out.join(format!("{name}{}.svg", if framed { ".framed" } else { "" }));
            std::fs::write(&file, svg::render(&buf, &opts)).unwrap();
            if png {
                to_png(&file);
            }
        }
        println!("{name}");
    }
    let _ = std::fs::remove_dir_all(&home);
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
