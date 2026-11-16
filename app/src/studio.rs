//! The main window: record, read back, and make it yours. Everything the
//! terminal app spreads over settings, look, clean-up and history screens,
//! as one window with real controls: pickers that open a menu, switches you
//! click, a shortcut recorder that hears the keys a terminal never sees.

use crate::capsule::srgb;
use crate::session::{Cmd, Phase, Status, STAGE};
use crate::viz;
use rune::tok::{self, motion, radius, space, type_, TextStyle, Theme};
use rune::{col, el, row, text, text_input, Color, Cx, El, Key, KeyEvent, Pixels, PopupMenu, ScrollSpec, TextEdit, Tx};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;
use wrat_core::config::Config;
use wrat_core::hotkeys::{self, Listener};
use wrat_core::onboard::Combo;
use wrat_core::{audio, engine, history, polish};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    History,
    Look,
    Engine,
    Shortcuts,
    Cleanup,
}

const TABS: [(Tab, &str, &str); 6] = [
    (Tab::Home, "home", "Dictate"),
    (Tab::History, "history", "History"),
    (Tab::Look, "look", "Look"),
    (Tab::Engine, "engine", "Speech"),
    (Tab::Shortcuts, "shortcuts", "Shortcuts"),
    (Tab::Cleanup, "cleanup", "Clean-up"),
];

/// The four hotkeys, in config order.
const SLOTS: [(&str, &str); 4] = [
    ("Dictate", "records whatever Source says"),
    ("System audio", "a call or a video, for this take"),
    ("Mic + system", "both at once, for this take"),
    ("Voice command", "select text, hold, say what to do with it"),
];

pub struct Studio {
    pub cfg: Config,
    pub status: Status,
    pub tab: Tab,
    pub history: Vec<history::Entry>,
    pub stage: Pixels,
    pub tx: Option<Sender<Cmd>>,
    /// Push the look to the capsule and the menu after a change.
    pub apply: Option<Arc<dyn Fn(&Config) + Send + Sync>>,
    pub listener: Option<Listener>,
    pub devices: Vec<String>,
    pub models: Vec<engine::ModelInfo>,
    pub api_key: TextEdit,
    pub instructions: TextEdit,
    /// Which hotkey is being recorded, if any, and the modifiers seen so far.
    pub capturing: Option<usize>,
    capture_mods: u64,
    /// One line of feedback under whatever was just changed.
    pub note: String,
    pub usage: (u64, usize),
    /// The history row that was just copied (it says so for a moment).
    pub copied: Option<usize>,
    pub show_raw: bool,
    /// The take's running clock, shared with the capsule.
    pub clock: rune::LiveText,
    /// Bring this window forward (the app was opened again while running).
    pub open_main: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Whatever must stay alive as long as the app does (the menu-bar item).
    pub keep: Vec<Box<dyn std::any::Any>>,
}

impl Studio {
    pub fn new(cfg: Config, stage: Pixels, clock: rune::LiveText) -> Studio {
        let mut s = Studio {
            api_key: TextEdit::new(""),
            instructions: TextEdit::new(cfg.polish.instructions.clone()),
            cfg,
            status: Status::default(),
            tab: Tab::Home,
            history: Vec::new(),
            stage,
            tx: None,
            apply: None,
            listener: None,
            devices: Vec::new(),
            models: Vec::new(),
            capturing: None,
            capture_mods: 0,
            note: String::new(),
            usage: (0, 0),
            copied: None,
            show_raw: false,
            clock,
            open_main: None,
            keep: Vec::new(),
        };
        s.reload();
        s
    }

    /// Re-read what lives outside the config: devices, models, history.
    pub fn reload(&mut self) {
        self.devices = audio::list_devices().unwrap_or_default();
        self.models = engine::models(&self.cfg.engine);
        self.history = history::load();
        self.usage = history::recordings_usage();
    }

    pub fn send(&self, cmd: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    /// A setting changed: write it, tell the recorder, restyle the capsule.
    fn changed(&mut self) {
        self.cfg.save();
        self.send(Cmd::ConfigChanged);
        if let Some(apply) = &self.apply {
            apply(&self.cfg);
        }
    }

    /// (Re)register the global hotkeys from the config. Main thread only.
    pub fn listen(&mut self) {
        self.listener = None;
        let Some(tx) = self.tx.clone() else { return };
        // The terminal app's daemon already holds these keys and passes them
        // on to us (see wrat-core's daemon). Listening as well would fire twice.
        if wrat_core::daemon::daemon_alive() {
            return;
        }
        match hotkeys::listen(&self.cfg, move |fired| {
            let _ = tx.send(Cmd::Fired(fired));
        }) {
            Ok(listener) => {
                if let Some(skipped) = listener.skipped.first() {
                    self.note = format!("Could not register {skipped}");
                }
                self.listener = Some(listener);
            }
            Err(e) if self.cfg.hotkeys().is_empty() => {
                let _ = e;
                self.note = "No shortcut set yet. Pick one under Shortcuts, or use the menu-bar icon.".into();
            }
            Err(e) => self.note = e,
        }
    }

    fn slot(&self, i: usize) -> &Option<String> {
        match i {
            1 => &self.cfg.hotkey_desktop,
            2 => &self.cfg.hotkey_both,
            3 => &self.cfg.hotkey_command,
            _ => &self.cfg.hotkey,
        }
    }

    fn set_slot(&mut self, i: usize, combo: Option<Combo>) {
        let text = combo.as_ref().map(Combo::canonical);
        // One combo, one job: binding it here takes it away from wherever else
        // it was, or two hotkeys would fight over the same keys.
        if let Some(t) = &text {
            for slot in [&mut self.cfg.hotkey, &mut self.cfg.hotkey_desktop, &mut self.cfg.hotkey_both, &mut self.cfg.hotkey_command] {
                if slot.as_deref() == Some(t.as_str()) {
                    *slot = None;
                }
            }
        }
        match i {
            1 => self.cfg.hotkey_desktop = text,
            2 => self.cfg.hotkey_both = text,
            3 => self.cfg.hotkey_command = text,
            _ => self.cfg.hotkey = text,
        }
        self.note = match &combo {
            Some(c) => format!("{} is now {}", SLOTS[i].0, crate::capsule::pretty(c)),
            None => format!("{} has no shortcut", SLOTS[i].0),
        };
        self.capturing = None;
        self.changed();
        self.listen();
        // A daemon from the terminal app would answer the same keys.
        if wrat_core::service::is_installed() {
            let _ = wrat_core::service::restart();
        }
    }

    fn dark(&self, cx: &Cx<Studio>) -> bool {
        match self.cfg.desk.appearance.as_str() {
            "dark" => true,
            "light" => false,
            _ => cx.system_dark(),
        }
    }
}

/// Everything a control needs to paint itself.
#[derive(Clone, Copy)]
struct Ink {
    t: Theme,
    accent: Color,
    hair: f32,
    dark: bool,
}

pub fn view(s: &Studio, cx: &mut Cx<Studio>) -> El {
    let dark = s.dark(cx);
    let pal = wrat_core::palette::by_name(&s.cfg.theme);
    let p = Ink {
        t: tok::theme(dark),
        accent: srgb(pal.rgb(if dark { 0.72 } else { 0.62 })),
        hair: 1.0 / cx.env().scale,
        dark,
    };
    let page = match s.tab {
        Tab::Home => home(s, p),
        Tab::History => history_page(s, p),
        Tab::Look => look(s, p),
        Tab::Engine => speech(s, p),
        Tab::Shortcuts => shortcuts(s, p),
        Tab::Cleanup => cleanup(s, p),
    };
    row()
        .key("window")
        .role("window")
        .w_full()
        .h_full()
        .fill(p.t.bg)
        .child(sidebar(s, p))
        .child(
            col().key("page").grow(1.0).h_full().min_h(0.0).child(
                col()
                    .key("scroll")
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec { stick_bottom: false })
                    .child(col().key(format!("content-{:?}", s.tab)).px(space::S6).pt(22.0).pb(space::S6).gap(18.0).child(page)),
            ),
        )
}

fn sidebar(s: &Studio, p: Ink) -> El {
    let t = p.t;
    let mut nav = col().key("nav").role("list").gap(2.0);
    for (tab, key, title) in TABS {
        let on = s.tab == tab;
        nav = nav.child(
            row()
                .key(key)
                .role("tab")
                .label(title)
                .checked(on)
                .focusable(true)
                .h(30.0)
                .px(10.0)
                .center_y()
                .radius(radius::MD)
                .fill(if on { t.hover } else { Color::TRANSPARENT })
                .hover(t.hover)
                .on_press_tx(move |s: &mut Studio, tx: &mut Tx| {
                    s.tab = tab;
                    s.capturing = None;
                    s.note.clear();
                    if tab == Tab::History {
                        s.history = history::load();
                        s.usage = history::recordings_usage();
                    }
                    tx.color_motion(motion::SNAPPY);
                })
                .child(text(title).font(if on { type_::TITLE } else { type_::BODY }).color(if on { t.text } else { t.text_secondary })),
        );
    }
    let (dot, state) = match &s.status.phase {
        Phase::Recording => (rune::oklch(0.66, 0.22, 25.0), "Recording".to_string()),
        Phase::Transcribing { .. } => (p.accent, "Transcribing".to_string()),
        Phase::Failed(_) => (rune::oklch(0.8, 0.15, 80.0), "Something went wrong".to_string()),
        _ => (rune::oklch(0.74, 0.17, 150.0), "Ready".to_string()),
    };
    col()
        .key("sidebar")
        .w(176.0)
        .h_full()
        .px(space::S3)
        .pt(46.0)
        .pb(space::S3)
        .gap(space::S3)
        .border_sides([0.0, p.hair, 0.0, 0.0], t.separator)
        .child(
            row().key("brand").px(10.0).gap(8.0).center_y().child(mark(p.accent)).child(
                text("wrat").font(TextStyle::new(15.0, 650.0)).color(t.text),
            ),
        )
        .child(nav)
        .child(el().key("fill").grow(1.0))
        .child(
            row()
                .key("state")
                .px(10.0)
                .gap(8.0)
                .center_y()
                .child(el().key("state-dot").size(7.0, 7.0).radius(3.5).fill(dot))
                .child(text(state).key("state-text").font(type_::LABEL).color(t.text_secondary)),
        )
}

fn mark(color: Color) -> El {
    let mut r = row().key("mark").gap(2.5).center_y().h(18.0);
    for (i, tall) in [8.0f32, 16.0, 11.0, 5.0].into_iter().enumerate() {
        r = r.child(el().key(format!("bar{i}")).size(3.0, tall).radius(1.5).fill(color));
    }
    r
}

// ── pages ───────────────────────────────────────────────────────────────────

fn heading(p: Ink, title: &str, aside: &str) -> El {
    col()
        .key("heading")
        .gap(3.0)
        .child(text(title).key("title").font(TextStyle::new(20.0, 650.0)).color(p.t.text))
        .children((!aside.is_empty()).then(|| text(aside.to_string()).key("aside").font(type_::BODY).color(p.t.text_secondary).wrap()))
}

fn home(s: &Studio, p: Ink) -> El {
    let t = p.t;
    let recording = s.status.phase == Phase::Recording;
    let busy = matches!(s.status.phase, Phase::Transcribing { .. });
    let hint = s.cfg.hotkey.as_deref().and_then(Combo::parse).map(|c| crate::capsule::pretty(&c)).unwrap_or_default();
    let label = match &s.status.phase {
        Phase::Recording => "Stop".to_string(),
        Phase::Transcribing { polishing: true } => "Cleaning up…".to_string(),
        Phase::Transcribing { .. } => "Transcribing…".to_string(),
        _ if hint.is_empty() => "Start dictation".to_string(),
        _ => format!("Start dictation  ·  {hint}"),
    };
    // The stage is always dark, like the capsule: the graphs are light on dark.
    let stage = col()
        .key("stage")
        .w_full()
        .radius(16.0)
        .fill(rune::oklch(0.16, 0.012, 285.0))
        .border(p.hair, Color::WHITE.alpha(0.08))
        .py(18.0)
        .gap(14.0)
        .items_center()
        .child(el().key("stage-graph").size(STAGE.0, STAGE.1).pixels(&s.stage))
        .child(
            row()
                .key("record")
                .role("button")
                .label(label.clone())
                .focusable(true)
                .h(38.0)
                .px(20.0)
                .gap(9.0)
                .center()
                .radius(19.0)
                .fill(if recording { rune::oklch(0.6, 0.21, 25.0) } else { p.accent })
                .opacity(if busy { 0.6 } else { 1.0 })
                .press(Color::BLACK.alpha(0.12))
                .on_press(|s: &mut Studio| s.send(Cmd::Toggle(None)))
                .child(el().key("record-dot").size(9.0, 9.0).radius(if recording { 2.0 } else { 4.5 }).fill(Color::WHITE))
                .child(text(label).key("record-label").font(TextStyle::new(13.5, 600.0)).color(Color::WHITE))
                .children(recording.then(|| {
                    text("0:00").key("record-clock").live_text(&s.clock).font(TextStyle::new(13.5, 600.0).features("'tnum' 1")).color(Color::WHITE.alpha(0.85))
                })),
        );

    let engine_line = format!(
        "{}  ·  {}  ·  {}",
        engine::label(&s.cfg.engine),
        short_model(&s.cfg),
        match s.cfg.source() {
            "desktop" => "system audio".to_string(),
            "both" => "mic + system audio".to_string(),
            _ => s.cfg.device.clone().unwrap_or_else(|| "default microphone".into()),
        }
    );

    let mut page = col().key("home").gap(16.0).child(stage).child(
        text(engine_line).key("engine-line").font(type_::LABEL).color(t.text_secondary),
    );
    if let Phase::Failed(why) = &s.status.phase {
        page = page.child(banner(p, "error", why, rune::oklch(0.8, 0.15, 80.0)));
    } else if let Some(notice) = &s.status.notice {
        page = page.child(banner(p, "notice", notice, p.accent));
    }
    if let Some(warning) = &s.status.warning {
        page = page.child(banner(p, "warning", warning, rune::oklch(0.8, 0.15, 80.0)));
    }
    if let Err(why) = engine::available(&s.cfg.engine, s.cfg.api_key_for(&s.cfg.engine).as_deref()) {
        page = page.child(banner(p, "engine-missing", &format!("{} isn't ready: {why}. See Speech.", engine::label(&s.cfg.engine)), rune::oklch(0.8, 0.15, 80.0)));
    }
    if let Some(last) = &s.status.last {
        let showing = if s.show_raw { s.status.raw.as_deref().unwrap_or(last) } else { last };
        let mut actions = row().key("last-actions").gap(space::S2).child(button(p, "copy-last", "Copy again", |s: &mut Studio| {
            if let Some(t) = &s.status.last {
                let _ = wrat_core::clipboard::copy(t);
                s.note = "Copied".into();
            }
        }));
        if s.status.raw.is_some() {
            actions = actions.child(button(p, "raw", if s.show_raw { "Show cleaned up" } else { "Show what I said" }, |s: &mut Studio| {
                s.show_raw = !s.show_raw
            }));
        }
        page = page.child(
            card(p, "last")
                .padding(14.0)
                .gap(12.0)
                .child(text("Last take").font(type_::SECTION).color(t.text_secondary))
                .child(text(showing.to_string()).key("last-text").font(TextStyle::new(14.0, 400.0).lh(21.0)).color(t.text).wrap().selectable(true))
                .child(actions),
        );
    } else {
        page = page.child(
            text("Tap your shortcut anywhere, talk, tap again. The words land on your clipboard, or straight in the app you were in. Hold the shortcut instead and it records only while you hold.")
                .key("intro")
                .font(TextStyle::new(13.0, 400.0).lh(20.0))
                .color(t.text_secondary)
                .wrap(),
        );
    }
    page.children((!s.note.is_empty()).then(|| note(p, &s.note)))
}

fn history_page(s: &Studio, p: Ink) -> El {
    let t = p.t;
    let mut list = col().key("entries").gap(space::S2);
    if s.history.is_empty() {
        list = list.child(text("Nothing yet. Your transcripts will collect here.").font(type_::BODY).color(t.text_secondary));
    }
    // The newest hundred: history is for "what did I say this morning", and a
    // year of takes as one flat list helps nobody.
    for (i, entry) in s.history.iter().take(100).enumerate() {
        let text_owned = entry.text.clone();
        let copied = s.copied == Some(i);
        list = list.child(
            col()
                .key(format!("entry{i}"))
                .role("button")
                .label("Copy this transcript")
                .focusable(true)
                .padding(12.0)
                .gap(5.0)
                .radius(radius::LG)
                .fill(t.card)
                .border(p.hair, if copied { p.accent } else { t.card_border })
                .hover(t.hover)
                .on_press(move |s: &mut Studio| {
                    if wrat_core::clipboard::copy(&text_owned).is_ok() {
                        s.copied = Some(i);
                    }
                })
                .child(
                    row()
                        .key("meta")
                        .justify_between()
                        .child(text(when(entry.timestamp)).font(type_::LABEL).color(t.text_secondary))
                        .child(text(if copied { "Copied".to_string() } else { engine::label(&entry.engine).to_string() }).font(type_::LABEL).color(if copied { p.accent } else { t.text_secondary })),
                )
                .child(text(entry.text.clone()).key("text").font(TextStyle::new(13.0, 400.0).lh(19.0)).color(t.text).wrap().max_lines(3)),
        );
    }
    let (bytes, files) = s.usage;
    let keep = match s.cfg.keep_days {
        0 => "forever",
        7 => "7",
        _ => "30",
    };
    col()
        .key("history")
        .gap(16.0)
        .child(heading(p, "History", "Click a transcript to copy it again."))
        .child(section(
            p,
            "recordings",
            "Recordings",
            vec![
                setting(p, "keep", "Keep recordings", "the audio of each take, as a small m4a", toggle(p, s.cfg.keep_recordings), Some(|s: &mut Studio| {
                    s.cfg.keep_recordings = !s.cfg.keep_recordings;
                    s.changed();
                })),
                setting(p, "keep-for", "Keep them for", &format!("{files} files, {} on disk now", size(bytes)), segmented(p, "keep-for", &[("7", "7 days"), ("30", "30 days"), ("forever", "Forever")], keep, |s, v| {
                    s.cfg.keep_days = v.parse().unwrap_or(0);
                    s.changed();
                    if s.cfg.keep_days > 0 {
                        let gone = history::prune_recordings(s.cfg.keep_days);
                        s.usage = history::recordings_usage();
                        s.note = format!("Removed {gone} recordings older than {} days", s.cfg.keep_days);
                    }
                }), None),
                setting(p, "folder", "Recordings folder", "", button(p, "open-folder", "Show in Finder", |_: &mut Studio| {
                    let dir = history::recordings_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    history::reveal(&dir);
                }), None),
            ],
        ))
        .children((!s.note.is_empty()).then(|| note(p, &s.note)))
        .child(list)
}

fn look(s: &Studio, p: Ink) -> El {
    let d = &s.cfg.desk;
    let stage = col()
        .key("look-stage")
        .w_full()
        .radius(16.0)
        .fill(rune::oklch(0.16, 0.012, 285.0))
        .border(p.hair, Color::WHITE.alpha(0.08))
        .py(14.0)
        .items_center()
        .child(el().key("stage-graph").size(STAGE.0, STAGE.1).pixels(&s.stage));
    let mut swatches = row().key("swatches").role("radiogroup").gap(8.0);
    for pal in wrat_core::palette::PALETTES.iter() {
        let name = pal.name;
        let on = s.cfg.theme == name;
        swatches = swatches.child(
            el().key(name)
                .role("radio")
                .label(name)
                .checked(on)
                .focusable(true)
                .size(34.0, 22.0)
                .radius(11.0)
                .linear_gradient(std::f32::consts::FRAC_PI_2, [(0.0, srgb(pal.rgb(0.3))), (0.55, srgb(pal.rgb(0.7))), (1.0, srgb(pal.rgb(0.97)))])
                .outline(if on { 2.0 } else { 0.0 }, 2.0, p.t.text)
                .on_press(move |s: &mut Studio| {
                    s.cfg.theme = name.to_string();
                    s.changed();
                }),
        );
    }
    col()
        .key("look")
        .gap(16.0)
        .child(heading(p, "Look", "What you see while you talk. It changes as you click."))
        .child(stage)
        .child(section(
            p,
            "graph",
            "Graph",
            vec![
                setting(p, "view", "View", "", segmented(p, "view", &viz::VIEWS, &d.viz, |s, v| {
                    s.cfg.desk.viz = v.to_string();
                    s.changed();
                }), None),
                setting(p, "colors", "Colors", "", swatches, None),
            ],
        ))
        .child(section(
            p,
            "capsule",
            "Capsule",
            vec![
                setting(p, "size", "Size", "", segmented(p, "size", &[("small", "Small"), ("medium", "Medium"), ("large", "Large")], &d.size, |s, v| {
                    s.cfg.desk.size = v.to_string();
                    s.changed();
                }), None),
                setting(p, "edge", "Sits at the", "of the screen your pointer is on", segmented(p, "edge", &[("top", "Top"), ("bottom", "Bottom")], &d.edge, |s, v| {
                    s.cfg.desk.edge = v.to_string();
                    s.changed();
                }), None),
                setting(p, "align", "Aligned", "", segmented(p, "align", &[("left", "Left"), ("center", "Center"), ("right", "Right")], &d.align, |s, v| {
                    s.cfg.desk.align = v.to_string();
                    s.changed();
                }), None),
                setting(p, "show", "On screen", "always leaves a small pill you can click", segmented(p, "show", &[("recording", "While recording"), ("always", "Always")], &d.show, |s, v| {
                    s.cfg.desk.show = v.to_string();
                    s.changed();
                }), None),
            ],
        ))
        .child(section(
            p,
            "window",
            "This window",
            vec![setting(p, "appearance", "Appearance", "", segmented(p, "appearance", &[("system", "System"), ("light", "Light"), ("dark", "Dark")], &d.appearance, |s, v| {
                s.cfg.desk.appearance = v.to_string();
                s.changed();
            }), None)],
        ))
}

fn speech(s: &Studio, p: Ink) -> El {
    let cloud = engine::is_cloud(&s.cfg.engine);
    let ready = engine::available(&s.cfg.engine, s.cfg.api_key_for(&s.cfg.engine).as_deref());
    let model = s.models.iter().find(|m| m.id == s.cfg.model_for(&s.cfg.engine)).map(|m| m.label.clone()).unwrap_or_else(|| short_model(&s.cfg));
    let mut engine_rows = vec![
        setting(p, "engine", "Engine", if cloud { "cloud: your audio goes to this provider, with your key" } else { "on this machine: nothing leaves it" }, picker(p, "engine-pick", engine::label(&s.cfg.engine), |s: &mut Studio, tx: &mut Tx| {
            let options: Vec<(String, String)> = engine::ENGINES
                .iter()
                .map(|id| {
                    let ok = engine::available(id, s.cfg.api_key_for(id).as_deref()).is_ok();
                    (id.to_string(), format!("{}{}", engine::label(id), if ok { "" } else if engine::is_cloud(id) { "  (needs a key)" } else { "  (not installed)" }))
                })
                .collect();
            tx.popup_menu(PopupMenu::picker(options, &s.cfg.engine), "engine-pick", |s: &mut Studio, picked, _| {
                if let Some(id) = picked {
                    s.cfg.engine = id.to_string();
                    s.models = engine::models(&s.cfg.engine);
                    s.api_key = TextEdit::new("");
                    s.note.clear();
                    s.changed();
                }
            });
        }), None),
        setting(p, "model", "Model", "", picker(p, "model-pick", &model, |s: &mut Studio, tx: &mut Tx| {
            let options: Vec<(String, String)> = s.models.iter().map(|m| (m.id.clone(), m.label.clone())).collect();
            let current = s.cfg.model_for(&s.cfg.engine);
            tx.popup_menu(PopupMenu::picker(options, &current), "model-pick", |s: &mut Studio, picked, _| {
                if let Some(id) = picked {
                    let engine = s.cfg.engine.clone();
                    s.cfg.models.insert(engine, id.to_string());
                    s.changed();
                }
            });
        }), None),
    ];
    if let Err(why) = &ready {
        if cloud {
            engine_rows.push(
                row()
                    .key("key-row")
                    .h(48.0)
                    .px(space::S3)
                    .gap(space::S2)
                    .center_y()
                    .child(
                        el().key("key-field")
                            .grow(1.0)
                            .h(30.0)
                            .px(space::S2)
                            .radius(radius::MD)
                            .fill(p.t.bg)
                            .border(p.hair, p.t.card_border)
                            .center_y()
                            .child(text_input(&s.api_key, type_::BODY).key("api-key").label("API key").color(p.t.text).on_edit(|s: &mut Studio| &mut s.api_key)),
                    )
                    .child(button(p, "save-key", "Save key", |s: &mut Studio| {
                        let key = s.api_key.text.trim().to_string();
                        if key.is_empty() {
                            s.note = "Paste the key into the field first".into();
                            return;
                        }
                        let engine = s.cfg.engine.clone();
                        s.cfg.api_keys.insert(engine, key);
                        s.api_key = TextEdit::new("");
                        s.note = "Key saved, readable only by you".into();
                        s.changed();
                    })),
            );
        }
        engine_rows.push(hint_row(p, "why", why));
    }
    let lang = s.cfg.language_label().to_string();
    col()
        .key("speech")
        .gap(16.0)
        .child(heading(p, "Speech", "Who turns your voice into text, and what it listens to."))
        .child(section(p, "engine", "Engine", engine_rows))
        .children((!s.note.is_empty()).then(|| note(p, &s.note)))
        .child(section(
            p,
            "input",
            "Listening to",
            vec![
                setting(p, "source", "Source", "", segmented(p, "source", &[("mic", "Microphone"), ("desktop", "System audio"), ("both", "Both")], s.cfg.source(), |s, v| {
                    s.cfg.source = v.to_string();
                    s.changed();
                }), None),
                setting(p, "mic", "Microphone", "", picker(p, "mic-pick", s.cfg.device.as_deref().unwrap_or("System default"), |s: &mut Studio, tx: &mut Tx| {
                    s.devices = audio::list_devices().unwrap_or_default();
                    let mut options = vec![(String::new(), "System default".to_string())];
                    options.extend(s.devices.iter().map(|d| (d.clone(), d.clone())));
                    let current = s.cfg.device.clone().unwrap_or_default();
                    tx.popup_menu(PopupMenu::picker(options, &current), "mic-pick", |s: &mut Studio, picked, _| {
                        if let Some(id) = picked {
                            s.cfg.device = (!id.is_empty()).then(|| id.to_string());
                            s.changed();
                        }
                    });
                }), None),
                setting(p, "language", "Language", "auto lets the model work it out", picker(p, "lang-pick", &lang, |s: &mut Studio, tx: &mut Tx| {
                    let options: Vec<(String, String)> = wrat_core::config::LANGS.iter().map(|l| (l.to_string(), l.to_string())).collect();
                    let current = s.cfg.language_label().to_string();
                    tx.popup_menu(PopupMenu::picker(options, &current), "lang-pick", |s: &mut Studio, picked, _| {
                        if let Some(id) = picked {
                            s.cfg.language = (id != "auto").then(|| id.to_string());
                            s.changed();
                        }
                    });
                }), None),
            ],
        ))
        .child(section(
            p,
            "output",
            "Then",
            vec![
                setting(p, "paste", "Paste into the app I was in", &paste_state(), toggle(p, s.cfg.auto_paste), Some(|s: &mut Studio| {
                    s.cfg.auto_paste = !s.cfg.auto_paste;
                    s.changed();
                    #[cfg(target_os = "macos")]
                    if s.cfg.auto_paste && !wrat_core::paste::can_post_keys() {
                        wrat_core::paste::open_accessibility_settings();
                        s.note = "Allow wrat under Accessibility so it can press paste for you".into();
                    }
                })),
            ],
        ))
}

fn paste_state() -> String {
    #[cfg(target_os = "macos")]
    {
        if wrat_core::paste::can_post_keys() {
            "allowed: the text goes straight in".to_string()
        } else {
            "needs Accessibility; until then it waits on the clipboard".to_string()
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        wrat_core::paste::setup_hint().to_string()
    }
}

fn shortcuts(s: &Studio, p: Ink) -> El {
    let t = p.t;
    let mut rows = Vec::new();
    for (i, (title, what)) in SLOTS.into_iter().enumerate() {
        let capturing = s.capturing == Some(i);
        let shown = if capturing {
            "Press keys…".to_string()
        } else {
            s.slot(i).as_deref().and_then(Combo::parse).map(|c| crate::capsule::pretty(&c)).unwrap_or_else(|| "Not set".into())
        };
        let set = s.slot(i).is_some();
        let chip = row()
            .key(format!("recorder{i}"))
            .role("button")
            .label(format!("Change the {title} shortcut"))
            .focusable(true)
            .h(28.0)
            .min_w(104.0)
            .px(space::S3)
            .center()
            .radius(radius::MD)
            .fill(if capturing { p.accent.alpha(0.18) } else { t.control_track })
            .border(p.hair, if capturing { p.accent } else { t.card_border })
            .hover(t.hover)
            .on_press_tx(move |s: &mut Studio, tx: &mut Tx| {
                if s.capturing == Some(i) {
                    s.capturing = None;
                    s.listen();
                    return;
                }
                // The shortcuts go quiet while one is being recorded, or
                // pressing the current one would start a take.
                s.listener = None;
                s.capturing = Some(i);
                s.capture_mods = 0;
                s.note = "Press the combination, or hold two modifiers and let go. Esc cancels, ⌫ removes it.".into();
                tx.wake_after(Duration::from_millis(30));
            })
            .child(text(shown).font(TextStyle::new(12.5, 550.0)).color(if set || capturing { t.text } else { t.text_secondary }));
        rows.push(setting(p, &format!("slot{i}"), title, what, chip, None));
    }
    col()
        .key("shortcuts")
        .gap(16.0)
        .child(heading(p, "Shortcuts", "They work everywhere, whatever app is in front. Tap to start and stop."))
        .child(section(p, "hotkeys", "Global shortcuts", rows))
        .children((!s.note.is_empty()).then(|| note(p, &s.note)))
        .child(section(
            p,
            "ptt",
            "Holding",
            vec![setting(p, "hold", "Hold to talk", "hold a shortcut and it records only while you hold it", toggle(p, s.cfg.push_to_talk()), Some(|s: &mut Studio| {
                s.cfg.push_to_talk = Some(!s.cfg.push_to_talk());
                s.changed();
                s.listen();
            }))],
        ))
        .child(
            text("Any combination works here, including ⌘ ones and bare modifier pairs like ⌃⇧, and function keys on their own (F13 to F19 are free on most keyboards).")
                .font(TextStyle::new(12.0, 400.0).lh(18.0))
                .color(t.text_secondary)
                .wrap(),
        )
}

fn cleanup(s: &Studio, p: Ink) -> El {
    let c = &s.cfg.polish;
    let backend = if c.backend.is_empty() { "Off".to_string() } else { polish::backend_label(&c.backend).to_string() };
    let style = if c.style.is_empty() { "clean".to_string() } else { c.style.clone() };
    let model = polish::model_for(&s.cfg, &c.backend);
    col()
        .key("cleanup")
        .gap(16.0)
        .child(heading(p, "Clean-up", "From rambling to writing. All optional; your own words are always one click away."))
        .child(section(
            p,
            "quick",
            "Without AI",
            vec![setting(p, "fillers", "Drop um and uh", "instant, on this machine", toggle(p, c.fillers), Some(|s: &mut Studio| {
                s.cfg.polish.fillers = !s.cfg.polish.fillers;
                s.changed();
            }))],
        ))
        .child(section(
            p,
            "rewrite",
            "AI rewrite",
            vec![
                setting(p, "backend", "Rewritten by", "", picker(p, "backend-pick", &backend, |s: &mut Studio, tx: &mut Tx| {
                    let options: Vec<(String, String)> = polish::BACKENDS.iter().map(|b| (b.to_string(), if b.is_empty() { "Off".to_string() } else { polish::backend_label(b).to_string() })).collect();
                    let current = s.cfg.polish.backend.clone();
                    tx.popup_menu(PopupMenu::picker(options, &current), "backend-pick", |s: &mut Studio, picked, _| {
                        if let Some(id) = picked {
                            s.cfg.polish.backend = id.to_string();
                            s.changed();
                        }
                    });
                }), None),
                setting(p, "polish-model", "Model", "", text(if c.backend.is_empty() { "—".to_string() } else { model }).font(type_::BODY).color(p.t.text_secondary), None),
                setting(p, "style", "Style", "", picker(p, "style-pick", &style, |s: &mut Studio, tx: &mut Tx| {
                    let options: Vec<(String, String)> = polish::STYLES.iter().map(|(id, _, what)| (id.to_string(), format!("{id}: {what}"))).collect();
                    let current = if s.cfg.polish.style.is_empty() { "clean".to_string() } else { s.cfg.polish.style.clone() };
                    tx.popup_menu(PopupMenu::picker(options, &current), "style-pick", |s: &mut Studio, picked, _| {
                        if let Some(id) = picked {
                            s.cfg.polish.style = id.to_string();
                            s.changed();
                        }
                    });
                }), None),
                row()
                    .key("instructions-row")
                    .h(48.0)
                    .px(space::S3)
                    .gap(space::S2)
                    .center_y()
                    .child(
                        el().key("instructions-field")
                            .grow(1.0)
                            .h(30.0)
                            .px(space::S2)
                            .radius(radius::MD)
                            .fill(p.t.bg)
                            .border(p.hair, p.t.card_border)
                            .center_y()
                            .child(text_input(&s.instructions, type_::BODY).key("instructions").label("Your own instructions").color(p.t.text).on_edit(|s: &mut Studio| &mut s.instructions)),
                    )
                    .child(button(p, "save-instructions", "Save", |s: &mut Studio| {
                        s.cfg.polish.instructions = s.instructions.text.trim().to_string();
                        s.note = "Followed on every rewrite from now on".into();
                        s.changed();
                    })),
                hint_row(p, "instructions-hint", "Your own instructions, in plain words: \"British spelling\", \"answer my emails in German\"."),
            ],
        ))
        .children((!s.note.is_empty()).then(|| note(p, &s.note)))
        .child(section(
            p,
            "words",
            "Your words",
            vec![
                setting(p, "dictionary", "Dictionary", "names and jargon, and heard -> written fixes", button(p, "open-dictionary", "Open", |_: &mut Studio| wrat_core::paste::open_file(&polish::dictionary_path())), None),
                setting(p, "snippets", "Snippets", "say a cue, get saved text word for word", button(p, "open-snippets", "Open", |_: &mut Studio| wrat_core::paste::open_file(&polish::snippets_path())), None),
                setting(p, "app-styles", "Style per app", "casual in Slack, email in Mail", button(p, "open-styles", "Open", |_: &mut Studio| wrat_core::paste::open_file(&polish::app_styles_path())), None),
            ],
        ))
}

// ── key handling: the shortcut recorder ─────────────────────────────────────

/// A key reached the window. While a shortcut is being recorded, it is the
/// shortcut.
pub fn on_key(s: &mut Studio, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(slot) = s.capturing else {
        if matches!(ev.key, Key::Command('w')) {
            tx.close_window();
            return true;
        }
        return false;
    };
    let name = match &ev.key {
        Key::Escape => {
            s.capturing = None;
            s.note.clear();
            s.listen();
            return true;
        }
        Key::Backspace | Key::Delete => {
            if slot == 0 {
                s.note = "The main shortcut can be changed but not removed".into();
                s.capturing = None;
                s.listen();
            } else {
                s.set_slot(slot, None);
            }
            return true;
        }
        Key::Function(n) => format!("f{n}"),
        Key::Enter => "enter".to_string(),
        Key::Tab => "tab".to_string(),
        Key::Text(t) if t == " " => "space".to_string(),
        Key::Text(_) | Key::Command(_) => {
            // The letter on the key, not what it types with the modifiers held
            // (alt+a is "å").
            let base = tx.key_base().or(match &ev.key {
                Key::Command(c) => Some(*c),
                Key::Text(t) => t.chars().next(),
                _ => None,
            });
            match base {
                Some(' ') => "space".to_string(),
                Some(c) if c.is_ascii_alphanumeric() || "-=,./`".contains(c) => c.to_ascii_lowercase().to_string(),
                _ => return true,
            }
        }
        _ => return true,
    };
    let m = ev.mods;
    let combo = Combo {
        cmd: if cfg!(target_os = "macos") { m.cmd } else { m.logo },
        ctrl: m.ctrl,
        alt: m.alt,
        shift: m.shift,
        key: name,
    };
    match Combo::parse(&combo.canonical()) {
        Some(ok) => s.set_slot(slot, Some(ok)),
        None => s.note = "Add ⌃, ⌥ or ⌘ to it: a plain key would fire every time you type it".into(),
    }
    true
}

/// Runs between frames. While recording a shortcut it watches the modifier
/// keys directly, which is how ⌃⇧ (no key at all) can be a shortcut.
pub fn poll(s: &mut Studio, _now: f64, tx: &mut Tx) -> bool {
    const DIRTY: u64 = 1 << 63;
    let Some(slot) = s.capturing else { return false };
    tx.wake_after(Duration::from_millis(30));
    let Some(held) = hotkeys::held_modifiers() else { return false };
    if held != 0 {
        s.capture_mods |= held;
        if hotkeys::other_key_held() {
            s.capture_mods |= DIRTY;
        }
        return false;
    }
    let seen = std::mem::take(&mut s.capture_mods);
    if seen & DIRTY != 0 || seen.count_ones() < 2 {
        return false;
    }
    s.set_slot(slot, Some(hotkeys::combo_from_mask(seen)));
    true
}

// ── controls ────────────────────────────────────────────────────────────────

fn card(p: Ink, key: &str) -> El {
    col()
        .key(key)
        .fill(p.t.card)
        .radius(radius::LG)
        .border(p.hair, p.t.card_border)
        .shadow(1.0, 2.0, p.t.shadow)
}

fn section(p: Ink, key: &str, title: &str, rows: Vec<El>) -> El {
    let mut c = card(p, "card").padding(space::S1);
    let n = rows.len();
    for (i, r) in rows.into_iter().enumerate() {
        c = c.child(r);
        if i + 1 < n {
            c = c.child(el().key(format!("sep{i}")).h(p.hair).mx(space::S3).fill(p.t.separator).a11y_hidden());
        }
    }
    col().key(key).gap(space::S2).child(text(title).key("header").font(type_::SECTION).color(p.t.text_secondary).ml(space::S3)).child(c)
}

/// One row: what it is, a line about it, and its control. With `flip`, the
/// whole row is the switch.
fn setting(p: Ink, key: &str, label: &str, about: &str, control: El, flip: Option<fn(&mut Studio)>) -> El {
    let mut words = col().key("words").gap(1.0).grow(1.0).child(text(label).key("label").font(type_::BODY).color(p.t.text));
    if !about.is_empty() {
        words = words.child(text(about.to_string()).key("about").font(TextStyle::new(11.5, 400.0)).color(p.t.text_secondary).truncate());
    }
    let mut r = row().key(key).min_h(if about.is_empty() { 44.0 } else { 52.0 }).px(space::S3).gap(space::S3).center_y().radius(radius::MD).label(label).child(words).child(control);
    if let Some(f) = flip {
        r = r.role("switch").hover(p.t.hover).press(p.t.press).focusable(true).on_press(f);
    }
    r
}

fn hint_row(p: Ink, key: &str, words: &str) -> El {
    row().key(key).px(space::S3).py(space::S2).child(text(words.to_string()).font(TextStyle::new(11.5, 400.0).lh(17.0)).color(p.t.text_secondary).wrap())
}

fn note(p: Ink, words: &str) -> El {
    text(words.to_string()).key("note").font(type_::LABEL).color(p.accent).ml(space::S3).wrap()
}

fn banner(p: Ink, key: &str, words: &str, tint: Color) -> El {
    row()
        .key(key)
        .w_full()
        .px(space::S3)
        .py(10.0)
        .gap(space::S2)
        .radius(radius::LG)
        .fill(tint.alpha(if p.dark { 0.12 } else { 0.16 }))
        .border(p.hair, tint.alpha(0.4))
        .child(col().key("words").grow(1.0).min_w(0.0).child(
            text(words.to_string()).font(TextStyle::new(12.5, 450.0).lh(18.0)).color(p.t.text).wrap().selectable(true),
        ))
}

fn toggle(p: Ink, on: bool) -> El {
    let (w, h, k) = (38.0, 22.0, 18.0);
    let inset = (h - k) / 2.0;
    el().key("switch")
        .size(w, h)
        .radius(h / 2.0)
        .fill(if on { p.accent } else { p.t.control_off })
        .motion(motion::SNAPPY)
        .a11y_hidden()
        .child(
            el().key("knob")
                .size(k, k)
                .absolute(if on { w - k - inset } else { inset }, inset)
                .radius(k / 2.0)
                .fill(p.t.knob)
                .shadow(1.0, 3.0, p.t.knob_shadow),
        )
}

/// Pick one of a few. `set` gets the chosen id.
fn segmented(p: Ink, key: &str, options: &[(&'static str, &'static str)], current: &str, set: fn(&mut Studio, &'static str)) -> El {
    let (h, pad) = (28.0, 2.0);
    let widths: Vec<f32> = options.iter().map(|(_, title)| (title.chars().count() as f32 * 6.6 + 22.0).max(46.0)).collect();
    let idx = options.iter().position(|(id, _)| *id == current).unwrap_or(0);
    let mut segs = row().key("segments");
    for (i, (id, title)) in options.iter().copied().enumerate() {
        let selected = i == idx;
        segs = segs.child(
            el().key(id)
                .role("segment")
                .label(title)
                .checked(selected)
                .focusable(true)
                .size(widths[i], h - 2.0 * pad)
                .center()
                .radius(radius::SM)
                .hover(if selected { Color::TRANSPARENT } else { p.t.hover })
                .on_press(move |s: &mut Studio| set(s, id))
                .child(text(title).font(type_::LABEL).color(if selected { p.t.text } else { p.t.text_secondary }).a11y_hidden()),
        );
    }
    el().key(format!("{key}-control"))
        .role("segmented")
        .size(widths.iter().sum::<f32>() + 2.0 * pad, h)
        .padding(pad)
        .radius(radius::MD)
        .fill(p.t.control_track)
        .motion(motion::SNAPPY)
        .child(
            el().key("indicator")
                .size(widths[idx], h - 2.0 * pad)
                .absolute(pad + widths[..idx].iter().sum::<f32>(), pad)
                .radius(radius::SM)
                .fill(p.t.indicator)
                .shadow(1.0, 3.0, p.t.shadow)
                .a11y_hidden(),
        )
        .child(segs)
}

/// A button that opens a menu of choices. `key` is also the menu's anchor.
fn picker(p: Ink, key: &'static str, shown: &str, open: fn(&mut Studio, &mut Tx)) -> El {
    row()
        .key(key)
        .role("combobox")
        .label(shown.to_string())
        .focusable(true)
        .h(28.0)
        .max_w(300.0)
        .px(space::S3)
        .gap(space::S2)
        .center_y()
        .radius(radius::MD)
        .fill(p.t.control_track)
        .border(p.hair, p.t.card_border)
        .hover(p.t.hover)
        .on_press_tx(open)
        .child(text(shown.to_string()).font(type_::BODY).color(p.t.text).truncate())
        .child(text("▾").font(TextStyle::new(10.0, 600.0)).color(p.t.text_secondary))
}

fn button(p: Ink, key: &str, label: &str, f: fn(&mut Studio)) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(28.0)
        .px(space::S3)
        .center()
        .radius(radius::MD)
        .fill(p.t.control_track)
        .border(p.hair, p.t.card_border)
        .hover(p.t.hover)
        .press(p.t.press)
        .on_press(f)
        .child(text(label).font(type_::LABEL).color(p.t.text))
}

// ── small things ────────────────────────────────────────────────────────────

fn short_model(cfg: &Config) -> String {
    let id = cfg.model_for(&cfg.engine);
    id.rsplit('/').next().unwrap_or(&id).to_string()
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.0} MB", b as f64 / (1u64 << 20) as f64),
        b => format!("{} KB", b >> 10),
    }
}

/// "just now", "12 min ago", "3 h ago", "4 days ago".
fn when(timestamp: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    match now.saturating_sub(timestamp) {
        s if s < 60 => "just now".to_string(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s if s < 2 * 86_400 => "yesterday".to_string(),
        s => format!("{} days ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    /// A window on made-up settings. Saves go to a throwaway folder: the test
    /// run sets HOME there (see the README), and this refuses to run otherwise
    /// rather than write test values into someone's real config.
    fn window() -> Option<Runtime<Studio>> {
        if std::env::var("WRAT_TEST_HOME").is_err() {
            eprintln!("skipped: run with WRAT_TEST_HOME=1 and HOME pointing at a scratch folder");
            return None;
        }
        let mut cfg = Config::default();
        cfg.hotkey = Some("ctrl+shift".into());
        let s = Studio::new(cfg, Pixels::new(), rune::LiveText::new("0:00"));
        let mut rt = Runtime::new(s, view, (800.0, 620.0), Env::new(true, 2.0));
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        Some(rt)
    }

    fn click(rt: &mut Runtime<Studio>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key:?} on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn the_sidebar_and_the_look_controls_do_what_they_say() {
        let Some(mut rt) = window() else { return };
        click(&mut rt, "look");
        assert_eq!(rt.state.tab, Tab::Look);
        click(&mut rt, "view-control/segments/bars");
        assert_eq!(rt.state.cfg.desk.viz, "bars");
        click(&mut rt, "swatches/ice");
        assert_eq!(rt.state.cfg.theme, "ice");
        click(&mut rt, "size-control/segments/large");
        assert_eq!(rt.state.cfg.desk.size, "large");
        click(&mut rt, "edge-control/segments/bottom");
        assert_eq!(rt.state.cfg.desk.edge, "bottom");
        // And it was written: a fresh read sees the same look.
        let on_disk = Config::load();
        assert_eq!((on_disk.desk.viz.as_str(), on_disk.theme.as_str(), on_disk.desk.edge.as_str()), ("bars", "ice", "bottom"));
    }

    #[test]
    fn the_recorder_takes_what_a_terminal_cannot() {
        let Some(mut rt) = window() else { return };
        click(&mut rt, "shortcuts");
        click(&mut rt, "recorder1");
        assert_eq!(rt.state.capturing, Some(1));
        // cmd+shift+K: a terminal never sees the cmd.
        rt.key(KeyEvent { key: Key::Command('k'), mods: Mods { cmd: true, shift: true, ..Mods::default() } });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.capturing, None);
        let want = if cfg!(target_os = "macos") { "cmd+shift+k" } else { "shift+k" };
        if cfg!(target_os = "macos") {
            assert_eq!(rt.state.cfg.hotkey_desktop.as_deref(), Some(want));
        }

        // A bare function key is a shortcut; a bare letter is not.
        click(&mut rt, "recorder2");
        rt.key(KeyEvent { key: Key::Function(18), mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.cfg.hotkey_both.as_deref(), Some("f18"));
        click(&mut rt, "recorder3");
        rt.key(KeyEvent { key: Key::Text("j".into()), mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.cfg.hotkey_command, None);
        assert_eq!(rt.state.capturing, Some(3), "still waiting for a usable combination");
        // Esc leaves it as it was; rebinding a combo moves it between slots.
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.capturing, None);
        click(&mut rt, "recorder3");
        rt.key(KeyEvent { key: Key::Function(18), mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.cfg.hotkey_command.as_deref(), Some("f18"));
        assert_eq!(rt.state.cfg.hotkey_both, None, "one combo, one job");
        // The main shortcut can't be removed, the others can.
        click(&mut rt, "recorder3");
        rt.key(KeyEvent { key: Key::Backspace, mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.cfg.hotkey_command, None);
        click(&mut rt, "recorder0");
        rt.key(KeyEvent { key: Key::Backspace, mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.cfg.hotkey.as_deref(), Some("ctrl+shift"));
    }
}
