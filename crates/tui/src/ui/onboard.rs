//! The setup screens. State lives in `onboard::Onboard`; key handling in
//! `app.rs`. A list of the steps on the left, the current one on the right.

use crate::app::{App, Hit};
use crate::engine;
use crate::onboard::{HotkeyPhase, InputKind, Onboard, Step};

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Padding, Paragraph, Wrap};
use ratatui::Frame;

use super::spectrogram::SpectrogramWidget;
use super::theme::Theme;
use super::{chrome, draw_input, draw_list, facts, level_gauge, Hits, KeyHit, Keys, ListRow};

const STEPS: [(Step, &str); 7] = [
    (Step::Welcome, "start"),
    (Step::Engine, "engine"),
    (Step::Model, "model"),
    (Step::Mic, "microphone"),
    (Step::Look, "look"),
    (Step::Hotkey, "hotkey"),
    (Step::Done, "done"),
];

fn step_index(step: Step) -> usize {
    STEPS.iter().position(|(s, _)| *s == step).unwrap_or(0)
}

pub fn draw_onboard(f: &mut Frame, app: &App, hits: &mut Hits) {
    let Some(ob) = &app.onboard else { return };
    // The look step is the look screen, the preview is the point.
    if ob.step == Step::Look {
        super::look::draw_look(f, app, hits);
        return;
    }
    let t = &app.theme();
    let current = step_index(ob.step);
    let status = Line::from(Span::styled(
        format!("step {} of {} ", current + 1, STEPS.len()),
        t.muted(),
    ));
    let message = (!ob.status.is_empty()).then(|| {
        let color = if ob.status.starts_with('✓') {
            t.ok
        } else if ob.status.starts_with('✗') {
            t.err
        } else {
            t.warn
        };
        Line::from(Span::styled(ob.status.clone(), Style::default().fg(color)))
    });
    let keys: Keys = match ob.step {
        Step::Welcome => &[
            ("enter", "start", KeyHit::Code('\r')),
            ("s", "skip setup", KeyHit::Code('s')),
            ("q", "quit", KeyHit::Code('q')),
        ],
        Step::Model if app.download.is_some() => &[
            ("↑↓", "choose", KeyHit::None),
            ("c", "cancel download", KeyHit::Code('c')),
            ("s", "skip step", KeyHit::Code('s')),
            ("q", "quit", KeyHit::Code('q')),
        ],
        Step::Engine | Step::Model => &[
            ("↑↓", "choose", KeyHit::None),
            ("enter", "select or install", KeyHit::Code('\r')),
            ("s", "skip step", KeyHit::Code('s')),
            ("q", "quit", KeyHit::Code('q')),
        ],
        Step::Mic => &[
            ("↑↓", "microphone", KeyHit::None),
            ("enter", "next", KeyHit::Code('\r')),
            ("q", "quit", KeyHit::Code('q')),
        ],
        Step::Look => &[],
        Step::Hotkey => match ob.hotkey_phase {
            HotkeyPhase::Capture => &[
                ("p", "presets", KeyHit::Code('p')),
                ("t", "type it", KeyHit::Code('t')),
                ("s", "skip", KeyHit::Code('s')),
                ("q", "quit", KeyHit::Code('q')),
            ],
            HotkeyPhase::Preset => &[
                ("↑↓", "choose", KeyHit::None),
                ("enter", "use combo", KeyHit::Code('\r')),
                ("esc", "back", KeyHit::Esc),
            ],
            HotkeyPhase::Type => &[
                ("enter", "use combo", KeyHit::Code('\r')),
                ("esc", "back", KeyHit::Esc),
            ],
            HotkeyPhase::Target => &[
                ("↑↓", "choose", KeyHit::None),
                ("enter", "apply", KeyHit::Code('\r')),
                ("b", "change combo", KeyHit::Code('b')),
            ],
        },
        Step::Done => &[("enter", "start recording", KeyHit::Code('\r'))],
    };
    let body = chrome(f, app, hits, status, message, Some(keys));

    let (steps_area, main) = if body.width >= 70 {
        let c = Layout::horizontal([Constraint::Length(20), Constraint::Fill(1)]).split(body);
        (Some(c[0]), c[1])
    } else {
        (None, body)
    };
    if let Some(area) = steps_area {
        let rows: Vec<ListRow> = STEPS
            .iter()
            .enumerate()
            .map(|(i, (_, name))| {
                let (mark, style) = if i < current {
                    ("✓", Style::default().fg(t.ok))
                } else if i == current {
                    ("›", Style::default().fg(t.accent))
                } else {
                    (" ", t.muted())
                };
                ListRow::new(vec![
                    Span::styled(format!("{mark} "), style),
                    Span::styled(
                        format!("{} {name}", i + 1),
                        if i == current { t.text() } else { t.muted() },
                    ),
                ])
            })
            .collect();
        draw_list(f, area, t, "setup", rows, current, false, None);
    }

    match ob.step {
        Step::Welcome => draw_welcome(f, main, t),
        Step::Engine => draw_engine(f, main, app, ob, hits),
        Step::Model => draw_model(f, main, app, ob, hits),
        Step::Mic => draw_mic(f, main, app, ob, hits),
        Step::Look => {}
        Step::Hotkey => draw_hotkey(f, main, app, ob, hits),
        Step::Done => draw_done(f, main, app, ob),
    }
}

fn draw_welcome(f: &mut Frame, area: Rect, t: &Theme) {
    let row = |name: &'static str, what: &'static str| {
        Line::from(vec![
            Span::styled(format!("  {name:<12}"), t.value()),
            Span::styled(what, t.text()),
        ])
    };
    let lines = vec![
        Line::from(Span::styled(
            "wrat records your voice and copies the transcript to the clipboard.",
            t.text(),
        )),
        Line::from(""),
        Line::from(Span::styled("Setup covers:", t.muted())),
        row(
            "engine",
            "where transcription runs: this machine or a cloud API",
        ),
        row("model", "downloaded and warmed up when needed"),
        row("microphone", "pick an input and check its level"),
        row("look", "what the record screen shows, and its colours"),
        row(
            "hotkey",
            "a system-wide shortcut, served by a login service",
        ),
        Line::from(""),
        Line::from(Span::styled(
            "Every step can be skipped and changed later under settings.",
            t.muted(),
        )),
    ];
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(t.block("start", true).padding(Padding::new(1, 1, 1, 0))),
        area,
    );
}

fn job_lines(ob: &Onboard, t: &Theme, max: usize) -> Vec<Line<'static>> {
    let Some(job) = &ob.install else {
        return Vec::new();
    };
    let mut lines = vec![Line::from(Span::styled(
        format!("running {}", job.label),
        Style::default().fg(t.warn),
    ))];
    if let Ok(log) = job.log.lock() {
        let skip = log.len().saturating_sub(max);
        for entry in log.iter().skip(skip) {
            lines.push(Line::from(Span::styled(
                entry.chars().take(100).collect::<String>(),
                t.muted(),
            )));
        }
    }
    lines
}

/// A heading line, a list, and a detail panel under it.
fn split3(area: Rect, head: u16, detail: u16) -> [Rect; 3] {
    let c = Layout::vertical([
        Constraint::Length(head),
        Constraint::Min(4),
        Constraint::Length(detail),
    ])
    .split(area);
    [c[0], c[1], c[2]]
}

fn draw_engine(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    let t = &app.theme();
    let [head, list, detail] = split3(area, 2, 7);
    let assessment = engine::assess_machine();
    f.render_widget(
        Paragraph::new(Span::styled(
            assessment.summary,
            Style::default().fg(if assessment.on_device_ok {
                t.ok
            } else {
                t.warn
            }),
        ))
        .wrap(Wrap { trim: true })
        .block(ratatui::widgets::Block::default().padding(Padding::horizontal(1))),
        head,
    );
    let rows: Vec<ListRow> = app
        .settings
        .engines
        .iter()
        .map(|row| {
            let (mark, color) = match row.available {
                Ok(()) => ("●", t.ok),
                Err(_) => ("○", t.dim),
            };
            let kind = if engine::is_cloud(&row.id) {
                "cloud"
            } else {
                "local"
            };
            ListRow::new(vec![
                Span::styled(format!("{mark} "), Style::default().fg(color)),
                Span::raw(row.label.clone()),
            ])
            .tag(Span::styled(kind, t.muted()))
        })
        .collect();
    draw_list(
        f,
        list,
        t,
        "engine",
        rows,
        ob.sel,
        true,
        Some((hits, &Hit::OnboardRow)),
    );

    if ob.input_kind == Some(InputKind::ApiKey) {
        let title = format!("{} API key", engine::label(&ob.key_engine));
        let field = Rect {
            height: 3.min(detail.height),
            ..detail
        };
        draw_input(f, field, t, &title, &"•".repeat(ob.input.len()));
    } else if ob.install.is_some() {
        f.render_widget(
            Paragraph::new(job_lines(ob, t, 4)).block(t.block("install", false)),
            detail,
        );
    } else if let Some(row) = app.settings.engines.get(ob.sel) {
        let text = match &row.available {
            Ok(()) => "ready".to_string(),
            Err(hint) => hint.clone(),
        };
        f.render_widget(
            Paragraph::new(Span::styled(text, t.text()))
                .wrap(Wrap { trim: true })
                .block(t.block(&row.label, false).padding(Padding::horizontal(1))),
            detail,
        );
    }
}

fn draw_model(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    let t = &app.theme();
    let [head, list, detail] = split3(area, 1, if ob.install.is_some() { 7 } else { 0 });
    f.render_widget(
        Paragraph::new(Span::styled(
            " larger models are more accurate, smaller ones faster",
            t.muted(),
        )),
        head,
    );
    super::draw_models(f, list, app, ob.sel, true, Some((hits, &Hit::OnboardRow)));
    if ob.install.is_some() {
        f.render_widget(
            Paragraph::new(job_lines(ob, t, 4)).block(t.block("install", false)),
            detail,
        );
    }
}

fn draw_mic(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    let t = &app.theme();
    let n = app.settings.devices.len().max(1) as u16 + 2;
    let c = Layout::vertical([
        Constraint::Length(n.min(area.height / 2)),
        Constraint::Length(3),
        Constraint::Min(3),
    ])
    .split(area);
    let rows: Vec<ListRow> = if app.settings.devices.is_empty() {
        vec![ListRow::new(vec![Span::styled(
            "no input devices found",
            Style::default().fg(t.err),
        )])]
    } else {
        app.settings
            .devices
            .iter()
            .map(|d| {
                let live = app.input_name() == Some(d.as_str());
                let row = ListRow::new(vec![Span::raw(d.clone())]);
                if live {
                    row.tag(Span::styled("live", Style::default().fg(t.ok)))
                } else {
                    row
                }
            })
            .collect()
    };
    draw_list(
        f,
        c[0],
        t,
        "microphone",
        rows,
        ob.sel,
        true,
        Some((hits, &Hit::OnboardRow)),
    );

    let (tag, color) = if ob.mic_ok {
        ("signal ok", t.ok)
    } else {
        ("speak to test", t.warn)
    };
    let block = t.block("level", false).title(
        Line::from(Span::styled(format!(" {tag} "), Style::default().fg(color))).right_aligned(),
    );
    let inner = block.inner(c[1]);
    f.render_widget(block, c[1]);
    level_gauge(f, inner, t, "", app.scenes[0].level);

    let block = t.block("spectrogram", false);
    let inner = block.inner(c[2]);
    f.render_widget(block, c[2]);
    f.render_widget(
        SpectrogramWidget {
            spectro: &app.scenes[0].spectro,
            palette: &app.palette(),
            dim: false,
        },
        inner,
    );
    t.clear_floor(f.buffer_mut(), inner);
}

fn draw_hotkey(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    let t = &app.theme();
    match ob.hotkey_phase {
        HotkeyPhase::Capture | HotkeyPhase::Type => {
            let lines = vec![
                Line::from(Span::styled(
                    "Press the combo to use for wrat.",
                    t.text().add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "It needs ctrl or alt, or hold two modifiers together (ctrl+shift) and let go.",
                    t.text(),
                )),
                Line::from(Span::styled(
                    "Tap it to start and stop a take, hold it to talk.",
                    t.text(),
                )),
                Line::from(""),
                Line::from(vec![
                    Span::styled("p", t.key()),
                    Span::styled(" lists presets, ", t.muted()),
                    Span::styled("t", t.key()),
                    Span::styled(" types a combo", t.muted()),
                ]),
            ];
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: true })
                    .block(t.block("hotkey", true).padding(Padding::new(1, 1, 1, 0))),
                area,
            );
            if ob.hotkey_phase == HotkeyPhase::Type {
                let field = Rect {
                    y: area.y + area.height.saturating_sub(4),
                    height: 3.min(area.height),
                    ..area
                };
                draw_input(f, field, t, "combo, e.g. cmd+shift+d", &ob.input);
            }
        }
        HotkeyPhase::Preset => {
            let rows: Vec<ListRow> = crate::onboard::presets()
                .iter()
                .map(|c| ListRow::new(vec![Span::raw(c.human())]))
                .collect();
            draw_list(
                f,
                area,
                t,
                "presets",
                rows,
                ob.sel,
                true,
                Some((hits, &Hit::OnboardRow)),
            );
        }
        HotkeyPhase::Target => {
            let combo = ob.combo.as_ref().map(|c| c.human()).unwrap_or_default();
            let [head, list, detail] = split3(area, 1, 7);
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(format!(" {combo}"), t.value().add_modifier(Modifier::BOLD)),
                    Span::styled(": where should it be registered?", t.muted()),
                ])),
                head,
            );
            let rows: Vec<ListRow> = ob
                .targets
                .iter()
                .map(|target| ListRow::new(vec![Span::raw(target.name.clone())]))
                .collect();
            draw_list(
                f,
                list,
                t,
                "targets",
                rows,
                ob.sel,
                true,
                Some((hits, &Hit::OnboardRow)),
            );
            if let Some(target) = ob.targets.get(ob.sel) {
                f.render_widget(
                    Paragraph::new(target.snippet.clone())
                        .style(t.muted())
                        .wrap(Wrap { trim: false })
                        .block(t.block("snippet", false).padding(Padding::horizontal(1))),
                    detail,
                );
            }
        }
    }
}

fn draw_done(f: &mut Frame, area: Rect, app: &App, ob: &Onboard) {
    let t = &app.theme();
    let rows = vec![
        ("engine", engine::label(&app.cfg.engine).to_string()),
        ("model", app.cfg.model_for(&app.cfg.engine)),
        (
            "microphone",
            app.cfg
                .device
                .clone()
                .unwrap_or_else(|| "system default".into()),
        ),
        ("theme", t.name.to_string()),
        (
            "hotkey",
            ob.hotkey_done
                .clone()
                .unwrap_or_else(|| "skipped, see extras/hotkeys.md".into()),
        ),
    ];
    let block = t.block("done", true).padding(Padding::new(1, 1, 1, 0));
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(facts(t, rows, 11), inner);
}
