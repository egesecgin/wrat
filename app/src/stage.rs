//! The stage: the capsule grown into a window of its own. Drag it anywhere,
//! make it any size, and the graph fills it. It floats above other windows
//! like the capsule does, and takes the same clicks and a few keys:
//! space starts and stops, v steps through the views, c through the colours.

use crate::capsule::srgb;
use crate::session::{Cmd, Phase, Status};
use crate::viz;
use rune::tok::{type_, TextStyle};
use rune::{col, el, row, text, Color, Cx, El, Key, KeyEvent, LiveText, LoopSpec, Pixels, Tx};
use std::sync::mpsc::Sender;
use std::sync::Arc;

pub struct Stage {
    pub status: Status,
    pub pixels: Pixels,
    pub clock: LiveText,
    /// The current view's id and the palette's name.
    pub view: String,
    pub theme: String,
    /// The main shortcut, spelled for people.
    pub hint: String,
    pub tx: Option<Sender<Cmd>>,
    /// The graph's size in points, as last laid out.
    pub graph: (f32, f32),
    /// The window's own size in points.
    pub size: (f32, f32),
    /// The window was closed: go back to the capsule, remember this size.
    pub closed: Option<Arc<dyn Fn((f32, f32)) + Send + Sync>>,
}

impl Stage {
    pub fn send(&self, cmd: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }
}

const INK: Color = Color::WHITE;
/// Room at the top for the window's own buttons.
const TOP: f32 = 28.0;
const BAR: f32 = 44.0;

pub fn view(s: &Stage, _: &mut Cx<Stage>) -> El {
    let pal = wrat_core::palette::by_name(&s.theme);
    let accent = srgb(pal.rgb(0.85));
    let recording = s.status.phase == Phase::Recording;
    let narrow = s.size.0 < 300.0;
    let view_name = viz::VIEWS.iter().find(|(id, _)| *id == s.view).map(|(_, name)| *name).unwrap_or("Wave");

    let state = match &s.status.phase {
        Phase::Recording => row()
            .key("state")
            .gap(8.0)
            .center_y()
            .child(el().key("dot").size(8.0, 8.0).radius(4.0).fill(rune::oklch(0.66, 0.22, 25.0)).looping(LoopSpec::opacity(1.2, 0.0, 0.35, 1.0)))
            .child(text("0:00").key("clock").live_text(&s.clock).font(TextStyle::new(13.0, 600.0).features("'tnum' 1")).color(INK.alpha(0.92))),
        Phase::Transcribing { polishing } => label(if *polishing { "Cleaning up" } else { "Transcribing" }, accent),
        Phase::Done { pasted } => label(if *pasted { "Pasted" } else { "Copied" }, rune::oklch(0.74, 0.17, 150.0)),
        Phase::Failed(why) => label(why.split(['.', ':']).next().unwrap_or(why).trim(), rune::oklch(0.8, 0.15, 80.0)),
        Phase::Idle => label(if s.hint.is_empty() { "Ready" } else { &s.hint }, INK.alpha(0.5)),
    };

    let mut bar = row().key("bar").h(BAR).w_full().px(12.0).gap(8.0).center_y().child(state).child(el().key("gap").grow(1.0));
    if !narrow {
        bar = bar
            .child(chip("view", view_name, |s: &mut Stage| s.send(Cmd::NextView)))
            .child(chip("colors", &s.theme, |s: &mut Stage| s.send(Cmd::NextColors)));
    }
    bar = bar.child(
        el().key("record")
            .role("button")
            .label(if recording { "Stop and transcribe" } else { "Start dictation" })
            .focusable(true)
            .size(30.0, 30.0)
            .radius(15.0)
            .center()
            .fill(if recording { rune::oklch(0.6, 0.21, 25.0) } else { accent })
            .press(Color::BLACK.alpha(0.15))
            .on_press(|s: &mut Stage| s.send(Cmd::Toggle(None)))
            .child(el().key("glyph").size(10.0, 10.0).radius(if recording { 2.0 } else { 5.0 }).fill(Color::WHITE)),
    );

    col()
        .key("stage")
        .w_full()
        .h_full()
        .fill(rune::oklch(0.15, 0.012, 285.0))
        .on_layout_tx(|s: &mut Stage, rect, _: &mut Tx| s.size = (rect[2], rect[3]))
        // The whole surface moves the window; the controls on it still click.
        .window_drag()
        .child(el().key("top").h(TOP).w_full())
        .child(
            el().key("graph")
                .grow(1.0)
                .w_full()
                .min_h(0.0)
                .mx(10.0)
                .pixels(&s.pixels)
                .on_layout_tx(|s: &mut Stage, rect, _: &mut Tx| {
                    let size = (rect[2], rect[3]);
                    if (size.0 - s.graph.0).abs() > 0.5 || (size.1 - s.graph.1).abs() > 0.5 {
                        s.graph = size;
                        s.send(Cmd::Stage(Some(size)));
                    }
                }),
        )
        .child(bar)
}

fn label(words: &str, color: Color) -> El {
    text(words.to_string()).key("state").font(type_::LABEL).color(color).truncate()
}

/// A small button naming what it steps through.
fn chip(key: &'static str, words: &str, f: fn(&mut Stage)) -> El {
    row()
        .key(key)
        .role("button")
        .label(format!("Next {key}"))
        .focusable(true)
        .h(24.0)
        .px(10.0)
        .center()
        .radius(12.0)
        .fill(INK.alpha(0.08))
        .hover(INK.alpha(0.14))
        .no_window_drag()
        .on_press(f)
        .child(text(words.to_string()).font(TextStyle::new(11.5, 550.0)).color(INK.alpha(0.82)))
}

pub fn on_key(s: &mut Stage, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match &ev.key {
        Key::Enter => s.send(Cmd::Toggle(None)),
        Key::Text(t) if t == " " => s.send(Cmd::Toggle(None)),
        Key::Text(t) if t.eq_ignore_ascii_case("v") => s.send(Cmd::NextView),
        Key::Text(t) if t.eq_ignore_ascii_case("c") => s.send(Cmd::NextColors),
        Key::Escape | Key::Command('w') => tx.close_window(),
        _ => return false,
    }
    true
}

/// A stage on made-up sound, for previews and snapshots.
pub fn demo(phase: Phase, view: &str, theme: &str, size: (f32, f32)) -> Stage {
    let pixels = Pixels::new();
    let (w, h) = (((size.0 - 20.0) * 2.0) as usize, ((size.1 - TOP - BAR) * 2.0) as usize);
    let signal = viz::demo_signal(2.6);
    pixels.set(w as u32, h as u32, viz::render(view, &signal, wrat_core::palette::by_name(theme), w, h, 2.0));
    Stage {
        status: Status { phase, ..Status::default() },
        pixels,
        clock: LiveText::new("0:07"),
        view: view.to_string(),
        theme: theme.to_string(),
        hint: "⌃X".to_string(),
        tx: None,
        graph: (0.0, 0.0),
        size,
        closed: None,
    }
}
