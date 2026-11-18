//! The capsule: the small floating pill that is all of wrat you see while you
//! talk. It sits above every app on the edge you chose, never takes focus (so
//! the app you are dictating into stays the app you are typing in), and tells
//! you three things: it hears you, how long you have been going, and what
//! became of your words.

use crate::session::{capsule_graph, capsule_size, Cmd, Phase, Status};
use rune::tok::{type_, TextStyle};
use rune::{col, el, row, text, Color, Cx, El, LiveText, LoopSpec, Pixels, PopupItem, PopupMenu, Tx};

use std::sync::mpsc::Sender;
use std::sync::Arc;

pub struct Capsule {
    pub status: Status,
    pub graph: Pixels,
    pub clock: LiveText,
    /// "small", "medium" or "large".
    pub size: String,
    /// The palette's name; the accent follows it.
    pub theme: String,
    /// Keep a quiet pill on screen between takes.
    pub idle_pill: bool,
    /// The main hotkey, spelled for people, for the idle pill.
    pub hint: String,
    pub tx: Option<Sender<Cmd>>,
    /// Bring the main window forward.
    pub open_main: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Grow into the stage window.
    pub expand: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Capsule {
    pub fn send(&self, cmd: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }
}

/// A shortcut the way the platform writes it: ⌃⇧ and ⌘K on a Mac,
/// Ctrl+Shift elsewhere.
pub fn pretty(combo: &wrat_core::onboard::Combo) -> String {
    if !cfg!(target_os = "macos") {
        return combo.human();
    }
    let mut out = String::new();
    for (held, glyph) in [(combo.ctrl, '⌃'), (combo.alt, '⌥'), (combo.shift, '⇧'), (combo.cmd, '⌘')] {
        if held {
            out.push(glyph);
        }
    }
    match combo.key.as_str() {
        "" => {}
        "space" => out.push_str("Space"),
        "enter" => out.push('↩'),
        "tab" => out.push('⇥'),
        key => out.push_str(&key.to_uppercase()),
    }
    out
}

/// An sRGB colour as Rune's.
pub fn srgb([r, g, b]: [u8; 3]) -> Color {
    rune::color::hex(&format!("#{r:02x}{g:02x}{b:02x}")).unwrap_or(Color::WHITE)
}

const INK: Color = Color::WHITE;
const TABULAR: TextStyle = TextStyle::new(12.5, 550.0).features("'tnum' 1");

pub fn view(c: &Capsule, _: &mut Cx<Capsule>) -> El {
    let (w, h) = capsule_size(&c.size);
    let pal = wrat_core::palette::by_name(&c.theme);
    let accent = srgb(pal.rgb(0.85));
    let big = c.size == "large";
    let label = if big { type_::BODY } else { type_::LABEL };

    let body = match &c.status.phase {
        Phase::Recording => {
            let (gw, gh) = capsule_graph(&c.size);
            row()
                .key("recording")
                .w_full()
                .h_full()
                .center_y()
                .gap(9.0)
                .child(
                    el().key("dot")
                        .size(8.0, 8.0)
                        .radius(4.0)
                        .fill(rune::oklch(0.66, 0.22, 25.0))
                        .looping(LoopSpec::opacity(1.2, 0.0, 0.35, 1.0)),
                )
                .child(el().key("graph").size(gw, gh).pixels(&c.graph))
                .child(
                    row().key("clock-box").w(34.0).justify_end().child(
                        text("0:00").key("clock").live_text(&c.clock).font(TABULAR).color(INK.alpha(0.92)),
                    ),
                )
        }
        Phase::Transcribing { polishing } => row()
            .key("working")
            .w_full()
            .h_full()
            .center()
            .gap(10.0)
            .child(dots(accent))
            .child(
                text(if *polishing { "Cleaning up" } else { "Transcribing" })
                    .key("label")
                    .font(label)
                    .color(INK.alpha(0.92)),
            ),
        Phase::Done { pasted } => row()
            .key("done")
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .child(badge("✓", rune::oklch(0.74, 0.17, 150.0)))
            .child(
                text(if *pasted { "Pasted" } else { "Copied" }).key("label").font(label).color(INK.alpha(0.95)),
            )
            .children(c.status.warning.as_ref().map(|_| {
                // Something minor went wrong (could not paste): the main
                // window has the sentence, this is just the flag.
                el().key("flag").size(6.0, 6.0).radius(3.0).fill(rune::oklch(0.8, 0.15, 80.0))
            })),
        Phase::Failed(why) => row()
            .key("failed")
            .w_full()
            .h_full()
            .center_y()
            .gap(8.0)
            .child(badge("!", rune::oklch(0.8, 0.15, 80.0)))
            .child(text(short(why)).key("label").font(type_::LABEL).color(INK.alpha(0.92)).truncate()),
        Phase::Idle => row()
            .key("idle")
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .child(mark(accent, 13.0))
            .child(text("wrat").key("label").font(label).color(INK.alpha(0.9)))
            .children((!c.hint.is_empty()).then(|| text(c.hint.clone()).key("hint").font(type_::LABEL).color(INK.alpha(0.5)))),
    };

    // Between takes the pill is smaller: present, not in the way.
    let idle = c.status.phase == Phase::Idle;
    let (pw, ph) = if idle { ((w * 0.52).max(118.0), (h - 8.0).max(28.0)) } else { (w, h) };
    let pill = row()
        .key("pill")
        .role("button")
        .label(match c.status.phase {
            Phase::Recording => "Stop and transcribe",
            _ => "Start dictation",
        })
        .size(pw, ph)
        .px(if idle { 12.0 } else { 14.0 })
        .radius(ph / 2.0)
        .fill(rune::oklch(0.16, 0.012, 285.0).alpha(0.96))
        .border(1.0, INK.alpha(0.13))
        .shadow(6.0, 18.0, Color::BLACK.alpha(0.35))
        .motion(rune::tok::motion::SNAPPY)
        .on_press(|c: &mut Capsule| c.send(Cmd::Toggle(None)))
        .on_secondary_press(|c: &mut Capsule, press, tx: &mut Tx| {
            let recording = c.status.phase == Phase::Recording;
            let menu = PopupMenu::new()
                .item(PopupItem::new("cancel", "Discard this take").enabled(recording))
                .separator()
                .item(PopupItem::new("expand", "Show as a window"))
                .item(PopupItem::new("open", "Open wrat"));
            tx.popup_menu(menu, press, |c: &mut Capsule, picked, _| match picked.as_deref() {
                Some("cancel") => c.send(Cmd::Cancel),
                Some("expand") => {
                    if let Some(expand) = &c.expand {
                        expand();
                    }
                }
                Some("open") => {
                    if let Some(open) = &c.open_main {
                        open();
                    }
                }
                _ => {}
            });
        })
        .child(body);
    col().key("capsule").w_full().h_full().center().child(pill)
}

/// Three dots taking turns, the universal "working on it".
fn dots(color: Color) -> El {
    let mut r = row().key("dots").gap(4.0).center_y();
    for i in 0..3 {
        r = r.child(
            el().key(format!("dot{i}"))
                .size(5.0, 5.0)
                .radius(2.5)
                .fill(color)
                .looping(LoopSpec::opacity(0.9, i as f64 * 0.18, 0.25, 1.0)),
        );
    }
    r
}

fn badge(glyph: &'static str, color: Color) -> El {
    el().key("badge")
        .size(18.0, 18.0)
        .radius(9.0)
        .fill(color.alpha(0.22))
        .center()
        .child(text(glyph).font(TextStyle::new(11.5, 700.0)).color(color))
}

/// wrat's mark, the icon's five bars, `tall` points high.
pub fn mark(color: Color, tall: f32) -> El {
    let wide = (tall / 6.0).max(2.0);
    let mut r = row().key("mark").gap(wide * 0.8).center_y().h(tall);
    for (i, share) in crate::icon::BARS.into_iter().enumerate() {
        r = r.child(el().key(format!("bar{i}")).size(wide, (tall * share).max(wide)).radius(wide / 2.0).fill(color));
    }
    r
}

/// Errors are sentences; the capsule has room for a few words.
fn short(why: &str) -> String {
    let first = why.split(['.', ':', '(']).next().unwrap_or(why).trim();
    let mut out: String = first.chars().take(46).collect();
    if first.chars().count() > 46 {
        out.push('…');
    }
    out
}

/// A capsule in each state, for previews and headless snapshots.
pub fn demo(phase: Phase, size: &str, theme: &str, view: &str) -> Capsule {
    let (gw, gh) = capsule_graph(size);
    let graph = Pixels::new();
    let signal = crate::viz::demo_signal(2.6);
    let (pw, ph) = ((gw * 2.0) as usize, (gh * 2.0) as usize);
    graph.set(
        pw as u32,
        ph as u32,
        crate::viz::render(view, &signal, wrat_core::palette::by_name(theme), pw, ph, 2.0),
    );
    Capsule {
        status: Status { phase, ..Status::default() },
        graph,
        clock: LiveText::new("0:07"),
        size: size.to_string(),
        theme: theme.to_string(),
        idle_pill: true,
        hint: "⌃⇧".to_string(),
        tx: None,
        open_main: None,
        expand: None,
    }
}
