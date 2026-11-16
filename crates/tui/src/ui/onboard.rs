//! Onboarding wizard rendering. State lives in `onboard::Onboard`; key
//! handling in `app.rs`. Everything is centered in a fixed-width column.

use crate::ui::theme::Heat;
use crate::app::{App, Hit};
use crate::engine::{self, ModelStatus};
use crate::onboard::{HotkeyPhase, InputKind, Onboard, Step};

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use super::{draw_input, draw_keybar, draw_list, theme, KeyHit};

type Hits = Vec<(Rect, Hit)>;

pub fn draw_onboard(f: &mut Frame, app: &App, hits: &mut Hits) {
    let ob = match &app.onboard {
        Some(ob) => ob,
        None => return,
    };
    let area = f.area();

    // Your look gets the whole window: the preview is the point.
    if ob.step == Step::Look {
        super::look::draw_look(f, app, hits);
        return;
    }

    // Drifting star field behind everything on the welcome screen.
    if ob.step == Step::Welcome {
        draw_starfield(f, area, app, ob.started.elapsed().as_secs_f32());
    }

    let width = 80.min(area.width);
    let column = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y,
        width,
        height: area.height,
    };
    let logo_rows = super::logo::cell_height() + 4; // logo + gap + dots + gap
    let chunks = Layout::vertical([
        Constraint::Length(1), // breathing room at the top
        Constraint::Length(logo_rows),
        Constraint::Min(8),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(column);
    let chunks = &chunks[1..]; // skip the spacer

    draw_top(f, chunks[0], ob, app);
    match ob.step {
        Step::Welcome => draw_welcome(f, chunks[1]),
        Step::Engine => draw_engine(f, chunks[1], app, ob, hits),
        Step::Model => draw_model(f, chunks[1], app, ob, hits),
        Step::Mic => draw_mic(f, chunks[1], app, ob, hits),
        Step::Look => {}
        Step::Hotkey => draw_hotkey(f, chunks[1], app, ob, hits),
        Step::Done => draw_done(f, chunks[1], app, ob),
    }

    f.render_widget(
        Paragraph::new(ob.status.clone())
            .style(Style::default().fg(theme::WARN))
            .wrap(Wrap { trim: true }),
        chunks[2],
    );

    let keys: &[(&str, &str, KeyHit)] = match ob.step {
        Step::Welcome => &[
            ("enter", "let's go", KeyHit::Code('\r')),
            ("s", "skip setup", KeyHit::Code('s')),
            ("q", "quit", KeyHit::Code('q')),
        ],
        Step::Engine | Step::Model => &[
            ("↑↓", "choose", KeyHit::None),
            ("enter", "select / install", KeyHit::Code('\r')),
            ("s", "skip step", KeyHit::Code('s')),
            ("q", "quit", KeyHit::Code('q')),
        ],
        Step::Mic => &[
            ("↑↓", "microphone", KeyHit::None),
            ("enter", "sounds good", KeyHit::Code('\r')),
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
                ("enter", "do it", KeyHit::Code('\r')),
                ("b", "re-pick key", KeyHit::Code('b')),
            ],
        },
        Step::Done => &[("enter", "start talking", KeyHit::Code('\r'))],
    };
    draw_keybar(f, chunks[3], keys, Some(hits));
}

/// Twinkling star field: deterministic noise per cell, phase-shifted by time
/// so stars fade in and out. Purely decorative, costs one pass over the area.
fn draw_starfield(f: &mut Frame, area: Rect, app: &App, elapsed: f32) {
    let pal = app.palette();
    let buf = f.buffer_mut();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let seed = super::viz_noise(x, y, 21);
            if seed > 0.06 {
                continue; // ~6% of cells are stars
            }
            // each star breathes on its own cycle
            let phase = super::viz_noise(x, y, 22) * std::f32::consts::TAU;
            let brightness = ((elapsed * 1.4 + phase).sin() * 0.5 + 0.5).powi(2);
            if brightness < 0.15 {
                continue;
            }
            let Some(cell) = buf.cell_mut((x, y)) else { continue };
            let big = super::viz_noise(x, y, 23) > 0.8;
            cell.set_char(if big && brightness > 0.7 { '✦' } else { '·' });
            cell.set_fg(pal.heat(0.25 + brightness * 0.45));
        }
    }
}

fn draw_top(f: &mut Frame, area: Rect, ob: &Onboard, app: &App) {
    let steps = [
        Step::Welcome,
        Step::Engine,
        Step::Model,
        Step::Mic,
        Step::Look,
        Step::Hotkey,
        Step::Done,
    ];
    let current = steps.iter().position(|x| *x == ob.step).unwrap_or(0);

    // Logo: assembles pixel by pixel on the welcome screen, solid afterwards.
    let reveal = if ob.step == Step::Welcome {
        (ob.started.elapsed().as_secs_f32() / 1.4).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let logo_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: super::logo::cell_height(),
    };
    f.render_widget(
        super::logo::LogoWidget {
            colors: &app.logo,
            reveal,
        },
        logo_area,
    );

    let dots: Vec<Span> = steps
        .iter()
        .enumerate()
        .flat_map(|(i, _)| {
            let reached = current >= i;
            let active = current == i;
            vec![
                Span::styled(
                    if reached { "●" } else { "○" },
                    Style::default().fg(if active {
                        theme::TEXT
                    } else if reached {
                        theme::ACCENT
                    } else {
                        theme::PANEL
                    }),
                ),
                Span::raw("  "),
            ]
        })
        .collect();
    let dots_area = Rect {
        x: area.x,
        y: area.y + super::logo::cell_height() + 1,
        width: area.width,
        height: 1,
    };
    f.render_widget(
        Paragraph::new(Line::from(dots)).alignment(Alignment::Center),
        dots_area,
    );
}

fn draw_welcome(f: &mut Frame, area: Rect) {
    let d = Style::default().fg(theme::DIM);
    let t = Style::default().fg(theme::TEXT);
    let step = |n: &'static str, parts: Vec<Span<'static>>| {
        let mut spans = vec![Span::styled(
            format!("   {n}   "),
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        )];
        spans.extend(parts);
        Line::from(spans)
    };
    let mut engine_line = vec![Span::styled("pick an engine, ", t)];
    engine_line.extend(super::sprite_device());
    engine_line.push(Span::styled(" on this device or ", t));
    engine_line.extend(super::sprite_cloud());
    engine_line.push(Span::styled(" in the cloud", t));

    let lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            "voice → text in your clipboard",
            t.add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(""),
        Line::from(Span::styled("this setup takes about a minute", d)),
        Line::from(""),
        step("1", engine_line),
        Line::from(""),
        step(
            "2",
            vec![Span::styled("pick a model (downloaded & warmed up for you)", t)],
        ),
        Line::from(""),
        step("3", vec![Span::styled("check your microphone", t)]),
        Line::from(""),
        step(
            "4",
            vec![Span::styled(
                "bind an OS-wide hotkey (daemon starts at login)",
                t,
            )],
        ),
        Line::from(""),
        Line::from(""),
        Line::from(Span::styled(
            "everything can be skipped and changed later in settings",
            d,
        )),
    ];
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

fn job_lines(ob: &Onboard, max: usize) -> Vec<Line<'static>> {
    let Some(job) = &ob.install else {
        return Vec::new();
    };
    let mut lines = vec![Line::from(Span::styled(
        format!("⠿ {}, running…", job.label),
        Style::default().fg(theme::WARN),
    ))];
    if let Ok(log) = job.log.lock() {
        let skip = log.len().saturating_sub(max);
        for entry in log.iter().skip(skip) {
            let trimmed: String = entry.chars().take(70).collect();
            lines.push(Line::from(Span::styled(
                format!("  {trimmed}"),
                Style::default().fg(theme::DIM),
            )));
        }
    }
    lines
}

fn draw_engine(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    let chunks =
        Layout::vertical([Constraint::Length(3), Constraint::Min(5), Constraint::Length(6)])
            .split(area);
    let assessment = engine::assess_machine();
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                "how should your voice become text?",
                Style::default()
                    .fg(theme::TEXT)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                assessment.summary,
                Style::default().fg(if assessment.on_device_ok {
                    theme::OK_GREEN
                } else {
                    theme::WARN
                }),
            )),
        ])
        .alignment(Alignment::Center),
        chunks[0],
    );

    let rows: Vec<(Line, Option<Line>)> = app
        .settings
        .engines
        .iter()
        .map(|row| {
            let (mark, color) = match row.available {
                Ok(()) => ("●", theme::OK_GREEN),
                Err(_) => ("○", theme::DIM),
            };
            let kind = if engine::is_cloud(&row.id) { "cloud" } else { "on device" };
            let mut spans = vec![Span::styled(format!("{mark} "), Style::default().fg(color))];
            spans.extend(super::engine_sprite(&row.id));
            spans.push(Span::raw(format!(" {:<12}", row.label)));
            spans.push(Span::styled(
                format!("  {kind}"),
                Style::default().fg(theme::DIM),
            ));
            (Line::from(spans), None)
        })
        .collect();
    draw_list(
        f,
        chunks[1],
        "engine",
        &rows,
        ob.sel,
        true,
        Some((hits, &|row| Hit::OnboardRow(row))),
        app.palette(),
        app.pulse_level(),
    );

    // Detail for the highlighted engine only, keeps the list airy.
    if ob.input_kind.is_none() && ob.install.is_none() {
        if let Some(row) = app.settings.engines.get(ob.sel) {
            let detail = match &row.available {
                Ok(()) => "ready to use, press enter".to_string(),
                Err(hint) => hint.clone(),
            };
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    detail,
                    Style::default().fg(theme::DIM),
                )))
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true }),
                chunks[2],
            );
        }
    }

    if ob.input_kind == Some(InputKind::ApiKey) {
        let title = format!("paste your {} API key", engine::label(&ob.key_engine));
        let box_area = Rect {
            x: chunks[2].x,
            y: chunks[2].y,
            width: chunks[2].width,
            height: 3.min(chunks[2].height),
        };
        draw_input(f, box_area, &title, &"•".repeat(ob.input.len()));
    } else {
        f.render_widget(Paragraph::new(job_lines(ob, 4)), chunks[2]);
    }
}

fn draw_model(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    let chunks =
        Layout::vertical([Constraint::Length(2), Constraint::Min(5), Constraint::Length(6)])
            .split(area);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "pick a model, bigger is more accurate, smaller is faster",
            Style::default()
                .fg(theme::TEXT)
                .add_modifier(Modifier::BOLD),
        )))
        .alignment(Alignment::Center),
        chunks[0],
    );

    let rows: Vec<(Line, Option<Line>)> = app
        .settings
        .models
        .iter()
        .map(|m| {
            let downloading = app
                .download
                .as_ref()
                .filter(|d| d.model_id == m.id)
                .and_then(|d| d.progress());
            let badge = if let Some(p) = downloading {
                Span::styled(
                    format!(" ⇣ {:>3.0}%", p * 100.0),
                    Style::default().fg(theme::WARN),
                )
            } else {
                match m.status {
                    ModelStatus::Installed => {
                        Span::styled(" ● ready", Style::default().fg(theme::OK_GREEN))
                    }
                    ModelStatus::AutoDownload => {
                        Span::styled(" ◌ will download", Style::default().fg(theme::DIM))
                    }
                    ModelStatus::NeedsDownload { .. } => {
                        Span::styled(" ⇣ download", Style::default().fg(theme::WARN))
                    }
                    ModelStatus::Cloud => Span::styled(" · cloud api", Style::default().fg(theme::DIM)),
                }
            };
            (
                Line::from(vec![Span::raw(m.label.clone()), badge]),
                Some(Line::from(Span::styled(
                    format!("  {}", m.detail),
                    Style::default().fg(theme::DIM),
                ))),
            )
        })
        .collect();
    draw_list(
        f,
        chunks[1],
        "model",
        &rows,
        ob.sel,
        true,
        Some((hits, &|row| Hit::OnboardRow(row))),
        app.palette(),
        app.pulse_level(),
    );
    f.render_widget(Paragraph::new(job_lines(ob, 4)), chunks[2]);
}

fn draw_mic(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    let chunks = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(4),
        Constraint::Length(1),
        Constraint::Length(5),
    ])
    .split(area);

    let headline = if ob.mic_ok {
        Line::from(Span::styled(
            "✓ loud and clear",
            Style::default()
                .fg(theme::OK_GREEN)
                .add_modifier(Modifier::BOLD),
        ))
    } else {
        Line::from(Span::styled(
            "say something…",
            Style::default()
                .fg(theme::TEXT)
                .add_modifier(Modifier::BOLD),
        ))
    };
    f.render_widget(Paragraph::new(headline).alignment(Alignment::Center), chunks[0]);

    let rows: Vec<(Line, Option<Line>)> = if app.settings.devices.is_empty() {
        vec![(
            Line::from(Span::styled(
                "no input devices found",
                Style::default().fg(theme::REC_RED),
            )),
            None,
        )]
    } else {
        app.settings
            .devices
            .iter()
            .map(|d| {
                let active = app
                    .capture
                    .as_ref()
                    .map(|c| c.device_name == *d)
                    .unwrap_or(false);
                let mut spans = vec![Span::raw(d.clone())];
                if active {
                    spans.push(Span::styled(" ✓ live", Style::default().fg(theme::OK_GREEN)));
                }
                (Line::from(spans), None)
            })
            .collect()
    };
    draw_list(
        f,
        chunks[1],
        "microphone",
        &rows,
        ob.sel,
        true,
        Some((hits, &|row| Hit::OnboardRow(row))),
        app.palette(),
        app.pulse_level(),
    );

    super::draw_meter(f, chunks[2], app.scenes[0].level, app.scenes[0].peak_hold);
    f.render_widget(
        super::spectrogram::SpectrogramWidget {
            spectro: &app.scenes[0].spectro,
            palette: app.palette(),
            dim: false,
        },
        chunks[3],
    );
}

fn draw_hotkey(f: &mut Frame, area: Rect, app: &App, ob: &Onboard, hits: &mut Hits) {
    match ob.hotkey_phase {
        HotkeyPhase::Capture => {
            let lines = vec![
                Line::from(Span::styled(
                    "press the key combo you want for wrat",
                    Style::default()
                        .fg(theme::TEXT)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "include ctrl or alt, or just hold two modifiers (ctrl+shift) and let go",
                    Style::default().fg(theme::DIM),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "tap to toggle, hold to talk. p has presets, t lets you type one",
                    Style::default().fg(theme::WARN),
                )),
            ];
            f.render_widget(
                Paragraph::new(lines)
                    .alignment(Alignment::Center)
                    .wrap(Wrap { trim: true }),
                area,
            );
        }
        HotkeyPhase::Preset => {
            let chunks = Layout::vertical([Constraint::Length(2), Constraint::Min(4)]).split(area);
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "pick a combo",
                    Style::default()
                        .fg(theme::TEXT)
                        .add_modifier(Modifier::BOLD),
                )))
                .alignment(Alignment::Center),
                chunks[0],
            );
            let rows: Vec<(Line, Option<Line>)> = crate::onboard::presets()
                .iter()
                .map(|c| (Line::from(Span::raw(c.human())), None))
                .collect();
            draw_list(
                f,
                chunks[1],
                "presets",
                &rows,
                ob.sel,
                true,
                Some((hits, &|row| Hit::OnboardRow(row))),
                app.palette(),
        app.pulse_level(),
            );
        }
        HotkeyPhase::Type => {
            let box_area = Rect {
                x: area.x,
                y: area.y + area.height.saturating_sub(3).min(2),
                width: area.width,
                height: 3.min(area.height),
            };
            draw_input(f, box_area, "type your combo, e.g. cmd+shift+d", &ob.input);
        }
        HotkeyPhase::Target => {
            let chunks =
                Layout::vertical([Constraint::Length(2), Constraint::Min(4), Constraint::Length(5)])
                    .split(area);
            let combo = ob.combo.as_ref().map(|c| c.human()).unwrap_or_default();
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        combo,
                        Style::default()
                            .fg(theme::ACCENT)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        ", how should it go live?",
                        Style::default().fg(theme::TEXT),
                    ),
                ]))
                .alignment(Alignment::Center),
                chunks[0],
            );
            let rows: Vec<(Line, Option<Line>)> = ob
                .targets
                .iter()
                .map(|t| (Line::from(Span::raw(t.name.clone())), None))
                .collect();
            draw_list(
                f,
                chunks[1],
                "hotkey home",
                &rows,
                ob.sel,
                true,
                Some((hits, &|row| Hit::OnboardRow(row))),
                app.palette(),
        app.pulse_level(),
            );

            if let Some(target) = ob.targets.get(ob.sel) {
                let preview = Paragraph::new(target.snippet.clone())
                    .style(Style::default().fg(theme::DIM))
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_set(super::pixel::FRAME)
                            .border_style(Style::default().fg(theme::PANEL)),
                    );
                f.render_widget(preview, chunks[2]);
            }
        }
    }
}

fn draw_done(f: &mut Frame, area: Rect, app: &App, ob: &Onboard) {
    let t = Style::default().fg(theme::TEXT);
    let ok = Style::default().fg(theme::OK_GREEN);
    let mut lines = vec![
        Line::from(Span::styled("✓ all set", ok.add_modifier(Modifier::BOLD))),
        Line::from(""),
        Line::from(vec![
            Span::styled("engine  ", Style::default().fg(theme::DIM)),
            Span::styled(engine::label(&app.cfg.engine).to_string(), t),
        ]),
        Line::from(vec![
            Span::styled("model   ", Style::default().fg(theme::DIM)),
            Span::styled(app.cfg.model_for(&app.cfg.engine), t),
        ]),
        Line::from(vec![
            Span::styled("mic     ", Style::default().fg(theme::DIM)),
            Span::styled(
                app.cfg
                    .device
                    .clone()
                    .unwrap_or_else(|| "system default".into()),
                t,
            ),
        ]),
    ];
    match &ob.hotkey_done {
        Some(summary) => lines.push(Line::from(vec![
            Span::styled("hotkey  ", Style::default().fg(theme::DIM)),
            Span::styled(summary.clone(), t),
        ])),
        None => lines.push(Line::from(vec![
            Span::styled("hotkey  ", Style::default().fg(theme::DIM)),
            Span::styled(
                "skipped, see extras/hotkeys.md anytime",
                Style::default().fg(theme::DIM),
            ),
        ])),
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "press enter and start talking",
        Style::default()
            .fg(theme::ACCENT)
            .add_modifier(Modifier::BOLD),
    )));
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        area,
    );
}
