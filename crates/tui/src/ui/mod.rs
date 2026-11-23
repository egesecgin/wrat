pub mod logo;
mod look;
mod onboard;
pub(crate) mod pixel;
mod spectrogram;
pub mod theme;
pub mod viz;

use crate::ui::theme::Heat;
use crate::app::{App, Hit, Screen, VizMode, OPTION_COUNT};
use crate::engine::{self, ModelStatus};
use crate::history;

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use spectrogram::SpectrogramWidget;
pub use viz::cell_noise as viz_noise;
use std::time::Instant;

type Hits = Vec<(Rect, Hit)>;

/// Seconds since the first frame, drives the "always alive" animations
/// (breathing borders, shimmer) without threading state everywhere.
pub(crate) fn anim_t() -> f32 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// Blend two RGB colors; falls back to `a` for non-RGB colors.
pub(crate) fn mix(a: Color, b: Color, f: f32) -> Color {
    let f = f.clamp(0.0, 1.0);
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => Color::Rgb(
            (ar as f32 + (br as f32 - ar as f32) * f) as u8,
            (ag as f32 + (bg as f32 - ag as f32) * f) as u8,
            (ab as f32 + (bb as f32 - ab as f32) * f) as u8,
        ),
        _ => a,
    }
}

// ── pixel sprites (no emojis) ───────────────────────────────────────────────
// Tiny 3-cell half-block drawings: each char packs two vertical pixels
// (fg = upper, bg would bleed, so lone pixels use ▀/▄ with fg only).

const SPRITE_DEVICE: Color = Color::Rgb(0x7d, 0xd4, 0xa8);
const SPRITE_CLOUD: Color = Color::Rgb(0x8f, 0xb8, 0xf2);

/// Monitor: full top row (screen), single center pixel below (stand).
pub(crate) fn sprite_device() -> Vec<Span<'static>> {
    vec![
        Span::styled("▀", Style::default().fg(SPRITE_DEVICE)),
        Span::styled("█", Style::default().fg(SPRITE_DEVICE)),
        Span::styled("▀", Style::default().fg(SPRITE_DEVICE)),
    ]
}

/// Cloud: single top bump, full lower body.
pub(crate) fn sprite_cloud() -> Vec<Span<'static>> {
    vec![
        Span::styled("▄", Style::default().fg(SPRITE_CLOUD)),
        Span::styled("█", Style::default().fg(SPRITE_CLOUD)),
        Span::styled("▄", Style::default().fg(SPRITE_CLOUD)),
    ]
}

pub(crate) fn engine_sprite(engine_id: &str) -> Vec<Span<'static>> {
    if engine::is_cloud(engine_id) {
        sprite_cloud()
    } else {
        sprite_device()
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let mut hits: Hits = Vec::new();
    match app.screen {
        Screen::Record => draw_record(f, app, &mut hits),
        Screen::Transcribing => draw_transcribing(f, app),
        Screen::Result => draw_result(f, app, &mut hits),
        Screen::Settings => draw_settings(f, app, &mut hits),
        Screen::Tucked => draw_tucked(f, app, &mut hits),
        Screen::History => draw_history(f, app, &mut hits),
        Screen::Onboard => onboard::draw_onboard(f, app, &mut hits),
        Screen::Look => look::draw_look(f, app, &mut hits),
        Screen::Polish => look::draw_polish(f, app, &mut hits),
    }
    if let Some(anim) = &app.finishing {
        let secs = viz::FINISH_MS as f32 / 1000.0;
        let progress = (anim.started.elapsed().as_secs_f32() / secs).clamp(0.0, 1.0);
        viz::draw_finish(f, f.area(), app.palette(), progress, anim.fx, anim.seed);
        hits.clear();
    }
    if let Some(anim) = &app.exiting {
        let progress = (anim.started.elapsed().as_secs_f32() / 0.45).clamp(0.0, 1.0);
        viz::draw_exit(f, f.area(), app.palette(), progress, anim.fx, anim.seed);
        hits.clear(); // no clicking mid-animation
    }
    app.hits = hits;
}

fn render_viz(f: &mut Frame, area: Rect, app: &App, pane: usize) {
    let s = &app.scenes[pane];
    let pal = app.palette();
    match app.viz_modes[pane] {
        VizMode::Waterfall => f.render_widget(
            SpectrogramWidget {
                spectro: &s.spectro,
                palette: pal,
                dim: false,
            },
            area,
        ),
        VizMode::Ridge => viz::draw_ridge(f, area, s, pal),
        VizMode::Bars => viz::draw_bars(f, area, s, pal),
        VizMode::Rings => viz::draw_rings(f, area, s, pal),
        VizMode::Duo => viz::draw_duo(f, area, s, pal),
        VizMode::Lissa => viz::draw_lissa(f, area, s, pal),
        VizMode::Matrix => viz::draw_matrix(f, area, s, pal),
        VizMode::Swarm => viz::draw_swarm(f, area, s, pal),
        VizMode::Flame => viz::draw_flame(f, area, s, pal),
        VizMode::Plasma => viz::draw_plasma(f, area, s, pal),
        VizMode::Warp => viz::draw_warp(f, area, s, pal),
        VizMode::Scope => viz::draw_scope(f, area, s, pal, false),
    }
}

// ── record ──────────────────────────────────────────────────────────────────

fn draw_record(f: &mut Frame, app: &App, hits: &mut Hits) {
    let area = f.area();
    draw_record_in(f, area, app, Some(hits));
}

/// The record screen, in any rectangle: the real one fills the window, the look
/// screen draws the very same thing as its preview (and passes no hits, since a
/// preview isn't clickable). Everything optional follows `cfg.look`.
pub(crate) fn draw_record_in(f: &mut Frame, area: Rect, app: &App, mut hits: Option<&mut Hits>) {
    let look = &app.cfg.look;
    let banner =
        app.engine_missing.is_some() || app.capture_error.is_some() || app.accessibility_hint;
    let two = app.two_panes();
    // The pixel clock wants three rows; a small area keeps one line so the
    // visualizer isn't squeezed out.
    let header_rows = match (look.clock.as_str(), look.info) {
        ("big", _) if area.height >= 16 && area.width >= 40 => pixel::BIG_H,
        ("off", false) => 0,
        _ => 1,
    };
    let keybar = look.keys && (hits.is_some() || area.height >= 10);
    let chunks = Layout::vertical([
        Constraint::Length(header_rows),
        Constraint::Length(banner as u16),
        Constraint::Length((look.meter && !two) as u16),
        Constraint::Min(3),
        Constraint::Length(keybar as u16),
    ])
    .split(area);

    draw_header(f, chunks[0], app);

    if banner {
        let msg = if let Some(e) = app.capture_error.as_deref() {
            format!("⚠ {e}")
        } else if app.engine_missing.is_some() {
            format!(
                "⚠ {} unavailable, {} · press s",
                engine::label(&app.cfg.engine),
                app.engine_missing.as_deref().unwrap_or("")
            )
        } else {
            "⚠ second-display position needs one grant: System Settings → Privacy & Security → Accessibility → enable Terminal".to_string()
        };
        f.render_widget(
            Paragraph::new(msg).style(Style::default().fg(theme::WARN)),
            chunks[1],
        );
    }

    if two {
        draw_two_panes(f, chunks[3], app, hits.as_deref_mut());
    } else {
        if look.meter {
            draw_meter(f, chunks[2], app.scenes[0].level, app.scenes[0].peak_hold);
        }
        render_viz(f, chunks[3], app, 0);
        if let Some(hits) = hits.as_deref_mut() {
            hits.push((chunks[3], Hit::Viz(0)));
        }
    }

    if keybar {
        let keys: &[(&str, &str, KeyHit)] = if app.capture.is_some() && two {
            &[
                ("enter", "transcribe", KeyHit::Code('\r')),
                ("tab", "pick graph", KeyHit::Tab),
                ("v", "its view", KeyHit::Code('v')),
                ("l", "look", KeyHit::Code('l')),
                ("h", "history", KeyHit::Code('h')),
                ("s", "settings", KeyHit::Code('s')),
                ("q", "quit", KeyHit::Code('q')),
            ]
        } else if app.capture.is_some() {
            &[
                ("enter", "transcribe", KeyHit::Code('\r')),
                ("v", "view", KeyHit::Code('v')),
                ("l", "look", KeyHit::Code('l')),
                ("h", "history", KeyHit::Code('h')),
                ("s", "settings", KeyHit::Code('s')),
                ("q", "quit", KeyHit::Code('q')),
            ]
        } else {
            &[
                ("r", "retry", KeyHit::Code('r')),
                ("l", "look", KeyHit::Code('l')),
                ("h", "history", KeyHit::Code('h')),
                ("s", "settings", KeyHit::Code('s')),
                ("q", "quit", KeyHit::Code('q')),
            ]
        };
        draw_keybar(f, chunks[4], keys, hits);
    }
}

/// Mic and system as two labelled graphs, each with its own level strip and
/// its own view. The focused one (tab, or a click) is what `v` changes.
fn draw_two_panes(f: &mut Frame, area: Rect, app: &App, mut hits: Option<&mut Hits>) {
    let side = match app.cfg.look.split.as_str() {
        "side" => true,
        "stacked" => false,
        _ => area.width >= 90 && area.width as f32 / area.height.max(1) as f32 > 2.2,
    };
    let split = if side {
        Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).split(area)
    } else {
        Layout::vertical([Constraint::Fill(1), Constraint::Fill(1)]).split(area)
    };
    for pane in 0..2 {
        let rect = split[pane];
        let label = app.pane_label(pane);
        let tint = if label == "system" { theme::SYSTEM } else { theme::ACCENT };
        let focused = app.pane == pane;
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(pixel::FRAME)
            .border_style(Style::default().fg(if focused { tint } else { theme::PANEL }))
            .title(pixel::chip(
                &format!("{label} · {}", app.viz_modes[pane].name()),
                tint,
            ));
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let scene = &app.scenes[pane];
        let viz_area = if app.cfg.look.meter && inner.height > 3 {
            let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(inner);
            draw_meter(f, rows[0], scene.level, scene.peak_hold);
            rows[1]
        } else {
            inner
        };
        render_viz(f, viz_area, app, pane);
        if let Some(hits) = hits.as_deref_mut() {
            hits.push((rect, Hit::Viz(pane)));
        }
    }
}

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 {
        return;
    }
    let look = &app.cfg.look;
    let secs = app.rec_seconds as u32;
    let blink = app.rec_seconds.fract() < 0.5;
    let (rec_color, label) = if app.capture.is_some() {
        (if blink { theme::REC_RED } else { theme::DIM }, "REC")
    } else {
        (theme::DIM, "OFF")
    };
    let source = Span::styled(
        format!(" {}", app.source_label()),
        Style::default().fg(if app.source_label() == "mic" {
            theme::DIM
        } else {
            theme::WARN
        }),
    );
    let device = app
        .capture
        .as_ref()
        .map(|c| c.device_name.clone())
        .unwrap_or_else(|| "no input".into());
    let mut engine_spans = engine_sprite(&app.cfg.engine);
    engine_spans.push(Span::styled(
        format!(
            " {} · {}",
            engine::label(&app.cfg.engine),
            short_model(app)
        ),
        Style::default().fg(theme::ACCENT),
    ));
    engine_spans.push(Span::raw(" "));

    if area.height < pixel::BIG_H {
        if look.clock != "off" {
            let left = Line::from(vec![
                Span::styled(" ● ", Style::default().fg(rec_color)),
                Span::styled(
                    format!("{label} {:02}:{:02}", secs / 60, secs % 60),
                    Style::default().fg(theme::TEXT).add_modifier(Modifier::BOLD),
                ),
                source,
            ]);
            f.render_widget(Paragraph::new(left), area);
        }
        if look.info {
            let mut spans = vec![
                Span::styled(device, Style::default().fg(theme::DIM)),
                Span::raw("  "),
            ];
            spans.extend(engine_spans);
            f.render_widget(
                Paragraph::new(Line::from(spans)).alignment(Alignment::Right),
                area,
            );
        }
        return;
    }

    // Pixel header: the clock in the pixel font on the left, the three facts
    // (what, with what, how it looks) stacked on the right.
    let clock = format!("{label} {:02}:{:02}", secs / 60, secs % 60);
    pixel::draw_big(f.buffer_mut(), area.x + 1, area.y, &clock, |i| {
        if i < label.len() {
            rec_color
        } else {
            theme::TEXT
        }
    });
    if !look.info {
        return;
    }
    let views = if app.two_panes() {
        format!("{} + {}", app.viz_modes[0].name(), app.viz_modes[1].name())
    } else {
        app.viz_modes[0].name().to_string()
    };
    let facts = vec![
        Line::from(vec![
            Span::styled(
                format!("{} ", app.source_label()),
                Style::default().fg(if app.source_label() == "mic" {
                    theme::DIM
                } else {
                    theme::WARN
                }),
            ),
            Span::styled(device, Style::default().fg(theme::DIM)),
            Span::raw(" "),
        ]),
        Line::from(engine_spans),
        Line::from(Span::styled(
            format!("{views} · {} ", app.palette().name),
            Style::default().fg(theme::DIM),
        )),
    ];
    let clock_end = pixel::big_width(&clock) + 3;
    let facts_area = Rect {
        x: area.x + clock_end.min(area.width),
        width: area.width.saturating_sub(clock_end),
        ..area
    };
    f.render_widget(Paragraph::new(facts).alignment(Alignment::Right), facts_area);
}

/// Rows a screen title gets: the pixel font when the window has room.
pub(crate) fn title_rows(area: Rect) -> u16 {
    if area.height >= 22 && area.width >= 50 {
        pixel::BIG_H + 1
    } else {
        1
    }
}

/// Screen heading. In the pixel font, with the palette running across it,
/// when `area` is tall enough; plain bold text otherwise.
pub(crate) fn draw_title(f: &mut Frame, area: Rect, app: &App, text: &str, aside: &str) {
    if area.height < pixel::BIG_H {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {text}"),
                    Style::default()
                        .fg(theme::ACCENT)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("   {aside}"), Style::default().fg(theme::DIM)),
            ])),
            area,
        );
        return;
    }
    let pal = app.palette();
    let n = text.chars().count().max(1) as f32;
    pixel::draw_big(f.buffer_mut(), area.x + 1, area.y, text, |i| {
        pal.heat(0.6 + 0.38 * i as f32 / n)
    });
    let x = area.x + 1 + pixel::big_width(text) + 3;
    if x < area.right() && !aside.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled(aside.to_string(), Style::default().fg(theme::DIM))),
            Rect {
                x,
                y: area.y + 1,
                width: area.right() - x,
                height: 1,
            },
        );
    }
}

fn short_model(app: &App) -> String {
    let id = app.cfg.model_for(&app.cfg.engine);
    id.rsplit('/').next().unwrap_or(&id).to_string()
}

pub(crate) fn draw_meter(f: &mut Frame, area: Rect, level: f32, peak_hold: f32) {
    let width = area.width as usize;
    if width == 0 {
        return;
    }
    let filled = ((level.clamp(0.0, 1.0) * width as f32) as usize).min(width);
    let peak_cell = ((peak_hold.clamp(0.0, 1.0) * width as f32) as usize).min(width - 1);
    let mut spans: Vec<Span> = Vec::with_capacity(width);
    for x in 0..width {
        let t = x as f32 / width as f32;
        if x == peak_cell && peak_hold > 0.01 {
            spans.push(Span::styled("▌", Style::default().fg(theme::meter(t))));
        } else if x < filled {
            spans.push(Span::styled("█", Style::default().fg(theme::meter(t))));
        } else {
            spans.push(Span::styled("·", Style::default().fg(theme::PANEL)));
        }
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

// ── transcribing ────────────────────────────────────────────────────────────

fn draw_transcribing(f: &mut Frame, app: &App) {
    let area = f.area();
    f.render_widget(
        SpectrogramWidget {
            spectro: &app.scenes[0].spectro,
            palette: app.palette(),
            dim: true,
        },
        area,
    );

    let elapsed = app
        .transcribe_started
        .map(|t| t.elapsed().as_secs_f32())
        .unwrap_or(0.0);
    let frame_idx = (elapsed * 12.0) as usize % theme::SPINNER.len();

    let box_area = centered(area, 44, 5);
    f.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(pixel::FRAME)
        .border_style(Style::default().fg(theme::ACCENT));
    let title = match &app.current_file {
        Some((name, i, total)) if *total > 1 => format!(" {name} ({i}/{total})…"),
        Some((name, ..)) => format!(" {name}…"),
        None if app.job_stage.load(std::sync::atomic::Ordering::Relaxed) == crate::app::STAGE_POLISHING => {
            " cleaning it up…".to_string()
        }
        None => " transcribing…".to_string(),
    };
    let lines = vec![
        Line::from(vec![
            Span::styled(theme::SPINNER[frame_idx], Style::default().fg(theme::ACCENT)),
            Span::styled(
                title,
                Style::default()
                    .fg(theme::TEXT)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            format!(
                "{} · {} · {:.1}s",
                engine::label(&app.cfg.engine),
                short_model(app),
                elapsed
            ),
            Style::default().fg(theme::DIM),
        )),
        Line::from(Span::styled("q cancel", Style::default().fg(theme::DIM))),
    ];
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .block(block),
        box_area,
    );
}

// ── result ──────────────────────────────────────────────────────────────────

fn draw_result(f: &mut Frame, app: &App, hits: &mut Hits) {
    let area = f.area();
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);

    let headline = if let Some(err) = &app.error {
        Line::from(vec![
            Span::styled(" ✗ ", Style::default().fg(theme::REC_RED)),
            Span::styled(
                err.clone(),
                Style::default()
                    .fg(theme::REC_RED)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        let flash = copied_flash(app.copied_at);
        Line::from(vec![
            Span::styled(" ✓ ", Style::default().fg(theme::OK_GREEN)),
            Span::styled(
                "copied to clipboard",
                Style::default().fg(flash).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                app.soft_warning
                    .as_deref()
                    .map(|w| format!("   ⚠ {w}"))
                    .unwrap_or_default(),
                Style::default().fg(theme::WARN),
            ),
        ])
    };
    f.render_widget(Paragraph::new(headline), chunks[0]);

    let body = app
        .transcript
        .clone()
        .unwrap_or_else(|| "(no transcript)".into());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(pixel::FRAME)
        .border_style(Style::default().fg(if app.error.is_some() {
            theme::REC_RED
        } else {
            theme::PANEL
        }))
        .title(pixel::chip("transcript", theme::PANEL));
    f.render_widget(
        Paragraph::new(body)
            .wrap(Wrap { trim: false })
            .style(Style::default().fg(theme::TEXT))
            .block(block),
        chunks[1],
    );

    let mut stats = format!(
        " {} · {} · {}s recorded",
        engine::label(&app.cfg.engine),
        short_model(app),
        app.rec_seconds as u32,
    );
    if let Some(took) = app.transcribe_took {
        stats.push_str(&format!(" · transcribed in {:.1}s", took.as_secs_f32()));
    }
    if let (Some(text), true) = (&app.transcript, app.rec_seconds > 1.0) {
        let words = text.split_whitespace().count() as f32;
        stats.push_str(&format!(" · {:.0} wpm", words * 60.0 / app.rec_seconds));
    }
    if app.raw_transcript.is_some() {
        stats.push_str(" · cleaned up, u shows the original");
    }
    f.render_widget(
        Paragraph::new(stats).style(Style::default().fg(theme::DIM)),
        chunks[2],
    );

    draw_keybar(
        f,
        chunks[3],
        &[
            ("enter", "quit", KeyHit::Code('\r')),
            ("r", "record again", KeyHit::Code('r')),
            ("c", "copy", KeyHit::Code('c')),
            ("h", "history", KeyHit::Code('h')),
            ("s", "settings", KeyHit::Code('s')),
        ],
        Some(hits),
    );
}

// ── tucked (post-transcription idle badge) ──────────────────────────────────

/// The compact resting state: the transcript is copied and waiting. One tap of
/// the hotkey (or enter) and it wakes into a fresh recording. The terminal
/// window is never resized, only its contents get quiet, where the window sits
/// and how big it is stays the user's call.
fn draw_tucked(f: &mut Frame, app: &App, hits: &mut Hits) {
    let full = f.area();
    // Sit the badge in the middle of whatever window the user has, with the
    // pixel "copied" on top when there's room for it.
    let big = full.height >= 9 && full.width >= pixel::big_width("copied") + 4;
    let block_h = if big { pixel::BIG_H + 1 + 3 } else { 3 };
    let top = full.y + full.height.saturating_sub(block_h) / 2;
    if big {
        let w = pixel::big_width("copied");
        let breathe = ((anim_t() * 1.6).sin() * 0.5 + 0.5) * 0.35;
        pixel::draw_big(
            f.buffer_mut(),
            full.x + (full.width - w) / 2,
            top,
            "copied",
            |_| mix(theme::OK_GREEN, theme::TEXT, breathe),
        );
    }
    let area = Rect {
        y: if big { top + pixel::BIG_H + 1 } else { top },
        height: 3.min(full.height),
        ..full
    };
    let pal = app.palette();
    // Gentle breathing dot so it reads as "alive, idle" at a glance.
    let pulse = ((anim_t() * 1.6).sin() * 0.5 + 0.5) * 0.5 + 0.5;

    let words = app
        .transcript
        .as_ref()
        .map(|t| t.split_whitespace().count())
        .unwrap_or(0);

    let lines = vec![
        Line::from(vec![
            Span::styled("● ", Style::default().fg(mix(theme::PANEL, pal.hot(), pulse))),
            // The pixel heading already says "copied" when it fits.
            Span::styled(
                if big { "in your clipboard" } else { "copied" },
                Style::default()
                    .fg(theme::OK_GREEN)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {words} words"),
                Style::default().fg(theme::DIM),
            ),
        ]),
        Line::from(Span::styled(
            "tap hotkey to record again",
            Style::default().fg(theme::DIM),
        )),
        Line::from(vec![
            Span::styled("h", Style::default().fg(theme::ACCENT)),
            Span::styled(" history   ", Style::default().fg(theme::DIM)),
            Span::styled("s", Style::default().fg(theme::ACCENT)),
            Span::styled(" settings   ", Style::default().fg(theme::DIM)),
            Span::styled("q", Style::default().fg(theme::ACCENT)),
            Span::styled(" quit", Style::default().fg(theme::DIM)),
        ]),
    ];
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
    // Clicking anywhere in the window starts a new recording.
    hits.push((full, Hit::Key(crossterm::event::KeyCode::Enter)));
}

// ── history ─────────────────────────────────────────────────────────────────

fn draw_history(f: &mut Frame, app: &App, hits: &mut Hits) {
    let area = f.area();
    let chunks = Layout::vertical([
        Constraint::Length(title_rows(area)),
        Constraint::Min(4),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);

    let count = app.history.len();
    draw_title(
        f,
        chunks[0],
        app,
        "history",
        &format!("{count} transcript{}", if count == 1 { "" } else { "s" }),
    );

    if app.history.is_empty() {
        f.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "nothing here yet, your transcripts will show up as you dictate",
                    Style::default().fg(theme::DIM),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    format!("saved recordings live in {}", history::recordings_dir().display()),
                    Style::default().fg(theme::DIM),
                )),
            ])
            .alignment(Alignment::Center),
            chunks[1],
        );
    } else {
        let cols =
            Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)])
                .split(chunks[1]);

        // Left: scrollable list of titles, each with a relative timestamp.
        let list_block = Block::default()
            .borders(Borders::ALL)
            .border_set(pixel::FRAME)
            .border_style(Style::default().fg(theme::ACCENT))
            .title(pixel::chip("transcripts", theme::ACCENT));
        let inner = list_block.inner(cols[0]);
        f.render_widget(list_block, cols[0]);

        let height = inner.height as usize;
        let sel = app.history_sel.min(app.history.len().saturating_sub(1));
        let scroll = if sel < height { 0 } else { sel + 1 - height };
        let pulse = app.pulse_level();
        let mut lines: Vec<Line> = Vec::new();
        for (i, entry) in app.history.iter().enumerate().skip(scroll).take(height) {
            let selected = i == sel;
            let title = entry.title();
            let width = inner.width.saturating_sub(4) as usize;
            let shown: String = if title.chars().count() > width {
                format!("{}…", title.chars().take(width.saturating_sub(1)).collect::<String>())
            } else {
                title
            };
            let style = if selected {
                Style::default()
                    .bg(mix(theme::PANEL, app.palette().hot(), pulse * 0.55))
                    .fg(if pulse > 0.5 {
                        Color::Rgb(0x10, 0x10, 0x18)
                    } else {
                        theme::TEXT
                    })
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::TEXT)
            };
            let marker = if selected {
                Span::styled("▸ ", Style::default().fg(app.palette().hot()))
            } else {
                Span::raw("  ")
            };
            lines.push(Line::from(vec![marker, Span::raw(shown)]).style(style));
            hits.push((
                Rect {
                    x: inner.x,
                    y: inner.y + (i - scroll) as u16,
                    width: inner.width,
                    height: 1,
                },
                Hit::HistoryRow(i),
            ));
        }
        f.render_widget(Paragraph::new(lines), inner);

        // Right: full transcript + metadata of the selected entry.
        if let Some(entry) = app.history.get(sel) {
            let meta = format!(
                " {} · {} · {}{}",
                relative_time(entry.timestamp),
                if entry.engine.is_empty() {
                    "?"
                } else {
                    engine::label(&entry.engine)
                },
                entry.model.rsplit('/').next().unwrap_or(&entry.model),
                if entry.audio.is_some() { " · audio saved" } else { "" },
            );
            let detail_block = Block::default()
                .borders(Borders::ALL)
                .border_set(pixel::FRAME)
                .border_style(Style::default().fg(theme::PANEL))
                .title(pixel::chip(meta.trim(), theme::PANEL));
            f.render_widget(
                Paragraph::new(entry.text.clone())
                    .wrap(Wrap { trim: false })
                    .style(Style::default().fg(theme::TEXT))
                    .block(detail_block),
                cols[1],
            );
        }
    }

    // Status line: where recordings live.
    f.render_widget(
        Paragraph::new(format!(
            " recordings folder: {}",
            history::recordings_dir().display()
        ))
        .style(Style::default().fg(theme::DIM)),
        chunks[2],
    );

    draw_keybar(
        f,
        chunks[3],
        &[
            ("↑↓", "browse", KeyHit::None),
            ("enter", "copy", KeyHit::Code('\r')),
            ("o", "open folder", KeyHit::Code('o')),
            ("d", "delete", KeyHit::Code('d')),
            ("esc", "back", KeyHit::Esc),
        ],
        Some(hits),
    );
}

/// "3m ago", "2h ago", "5d ago", or a date for older entries.
fn relative_time(ts: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(ts);
    let diff = now.saturating_sub(ts);
    match diff {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", diff / 60),
        3600..=86399 => format!("{}h ago", diff / 3600),
        86400..=604799 => format!("{}d ago", diff / 86400),
        _ => format!("{}w ago", diff / 604800),
    }
}

fn copied_flash(copied_at: Option<Instant>) -> Color {
    let Some(at) = copied_at else {
        return theme::OK_GREEN;
    };
    let t = at.elapsed().as_secs_f32();
    if t > 1.0 {
        return theme::OK_GREEN;
    }
    let pulse = 1.0 - t;
    let mix = |a: u8| a.saturating_add(((255 - a as u16) as f32 * pulse * 0.8) as u8);
    Color::Rgb(mix(0x67), mix(0xe0), mix(0x8a))
}

// ── settings ────────────────────────────────────────────────────────────────

fn draw_settings(f: &mut Frame, app: &App, hits: &mut Hits) {
    let area = f.area();
    let chunks = Layout::vertical([
        Constraint::Length(title_rows(area)),
        Constraint::Min(6),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);

    draw_title(f, chunks[0], app, "settings", "");

    // Panels hug their content instead of stretching to the floor.
    let s = &app.settings;
    let content_rows = (s.engines.len())
        .max(s.models.len() * 2)
        .max(s.devices.len())
        .max(OPTION_COUNT) as u16
        + 2; // borders
    let panel_area = Rect {
        x: chunks[1].x,
        y: chunks[1].y,
        width: chunks[1].width,
        height: content_rows.min(chunks[1].height),
    };
    // Engines and options are fixed vocabulary, so they get exactly the width
    // their rows need; model and mic names vary and share whatever is left.
    let cols = Layout::horizontal([
        Constraint::Length(23),
        Constraint::Fill(1),
        Constraint::Fill(1),
        Constraint::Length(26),
    ])
    .split(panel_area);

    // engines, on-device first (list order), icons mark the difference
    let engine_rows: Vec<(Line, Option<Line>)> = s
        .engines
        .iter()
        .map(|row| {
            let (mark, color) = match row.available {
                Ok(()) => ("●", theme::OK_GREEN),
                Err(_) => ("○", theme::DIM),
            };
            let active = row.id == app.cfg.engine;
            let mut spans = vec![Span::styled(format!("{mark} "), Style::default().fg(color))];
            spans.extend(engine_sprite(&row.id));
            spans.push(Span::raw(format!(" {}", row.label)));
            if active {
                spans.push(Span::styled(" ✓", Style::default().fg(theme::ACCENT)));
            }
            (Line::from(spans), None)
        })
        .collect();
    draw_list(
        f,
        cols[0],
        "engine",
        &engine_rows,
        s.engine_idx,
        s.panel == 0,
        Some((hits, &|row| Hit::SettingsRow { panel: 0, row })),
        app.palette(),
        app.pulse_level(),
    );

    // models
    let model_rows: Vec<(Line, Option<Line>)> = s
        .models
        .iter()
        .map(|m| {
            let active = m.id == app.cfg.model_for(&app.cfg.engine);
            let downloading = app
                .download
                .as_ref()
                .filter(|d| d.model_id == m.id && d.engine == app.cfg.engine);
            let badge = if let Some(dl) = downloading {
                match dl.progress() {
                    Some(p) => Span::styled(
                        format!(" ⇣ {:>3.0}%", p * 100.0),
                        Style::default().fg(theme::WARN),
                    ),
                    None => Span::styled(" ⇣ …", Style::default().fg(theme::WARN)),
                }
            } else {
                match m.status {
                    ModelStatus::Installed => {
                        Span::styled(" ●", Style::default().fg(theme::OK_GREEN))
                    }
                    ModelStatus::AutoDownload => {
                        Span::styled(" ◌ auto", Style::default().fg(theme::DIM))
                    }
                    ModelStatus::NeedsDownload { .. } => {
                        Span::styled(" ⇣ get", Style::default().fg(theme::WARN))
                    }
                    ModelStatus::Cloud => Span::styled(" · api", Style::default().fg(theme::DIM)),
                }
            };
            let mut spans = vec![Span::raw(m.label.clone()), badge];
            if active {
                spans.push(Span::styled(" ✓", Style::default().fg(theme::ACCENT)));
            }
            let detail = Line::from(Span::styled(
                format!("  {}", m.detail),
                Style::default().fg(theme::DIM),
            ));
            (Line::from(spans), Some(detail))
        })
        .collect();
    draw_list(
        f,
        cols[1],
        "model",
        &model_rows,
        s.model_idx,
        s.panel == 1,
        Some((hits, &|row| Hit::SettingsRow { panel: 1, row })),
        app.palette(),
        app.pulse_level(),
    );

    // microphones
    let device_rows: Vec<(Line, Option<Line>)> = if s.devices.is_empty() {
        vec![(
            Line::from(Span::styled("no devices", Style::default().fg(theme::DIM))),
            None,
        )]
    } else {
        s.devices
            .iter()
            .map(|d| {
                let active = app.cfg.device.as_deref() == Some(d.as_str());
                let mut spans = vec![Span::raw(d.clone())];
                if active {
                    spans.push(Span::styled(" ✓", Style::default().fg(theme::ACCENT)));
                }
                (Line::from(spans), None)
            })
            .collect()
    };
    draw_list(
        f,
        cols[2],
        "microphone",
        &device_rows,
        s.device_idx,
        s.panel == 2,
        Some((hits, &|row| Hit::SettingsRow { panel: 2, row })),
        app.palette(),
        app.pulse_level(),
    );

    // options
    let opt = |label: &str, value: String| -> (Line, Option<Line>) {
        (
            Line::from(vec![
                Span::raw(format!("{label} ")),
                Span::styled(value, Style::default().fg(theme::ACCENT)),
            ]),
            None,
        )
    };
    let option_rows = vec![
        opt(
            "record:",
            match app.cfg.source() {
                "desktop" => "desktop audio".into(),
                "both" => "mic + desktop".into(),
                _ => "microphone".to_string(),
            },
        ),
        opt("language:", app.cfg.language_label().to_string()),
        opt(
            "quit after copy:",
            if app.cfg.quit_after_copy { "on" } else { "off" }.into(),
        ),
        opt(
            "keep recordings:",
            if app.cfg.keep_recordings { "on" } else { "off" }.into(),
        ),
        opt("visualizer:", app.viz_modes[0].name().into()),
        opt("theme:", app.palette().name.into()),
        opt(
            "surprise me:",
            if app.cfg.randomize { "on" } else { "off" }.into(),
        ),
        opt("done animation:", app.cfg.finish_label().into()),
        opt(
            "hotkey:",
            app.cfg.hotkey.clone().unwrap_or_else(|| "not set".into()),
        ),
        opt(
            "sys hotkey:",
            app.cfg
                .hotkey_desktop
                .clone()
                .unwrap_or_else(|| "not set".into()),
        ),
        opt(
            "mix hotkey:",
            app.cfg
                .hotkey_both
                .clone()
                .unwrap_or_else(|| "not set".into()),
        ),
        opt(
            "push to talk:",
            if app.cfg.push_to_talk() { "hold" } else { "off" }.into(),
        ),
        opt(
            "cmd hotkey:",
            app.cfg
                .hotkey_command
                .clone()
                .unwrap_or_else(|| "not set".into()),
        ),
        opt("auto paste:", if app.cfg.auto_paste { "on" } else { "off" }.into()),
        opt("your look:", "open →".into()),
        opt(
            "clean-up:",
            if app.cfg.polish.backend.is_empty() && !app.cfg.polish.fillers {
                "off →".into()
            } else {
                "on →".into()
            },
        ),
        opt(
            "mic + desktop:",
            if app.cfg.desk.split { "two graphs" } else { "one graph" }.into(),
        ),
    ];
    debug_assert_eq!(option_rows.len(), OPTION_COUNT);
    draw_list(
        f,
        cols[3],
        "options",
        &option_rows,
        s.option_idx,
        s.panel == 3,
        Some((hits, &|row| Hit::SettingsRow { panel: 3, row })),
        app.palette(),
        app.pulse_level(),
    );

    // status line
    let status = if app.hotkey_capture {
        " press a combo, or hold modifiers together and let go · t types one · x removes it · esc cancels"
            .to_string()
    } else if app.hotkey_typing {
        " type the combo and press enter · esc cancels".to_string()
    } else if let Some(dl) = &app.download {
        match dl.progress() {
            Some(p) => format!(" downloading {}, {:.0}%", dl.model_id, p * 100.0),
            None => format!(" downloading {}…", dl.model_id),
        }
    } else if !s.status.is_empty() {
        format!(" {}", s.status)
    } else if s.panel == 0 {
        s.engines
            .get(s.engine_idx)
            .and_then(|r| r.available.as_ref().err())
            .map(|hint| format!(" ○ {hint}  (enter to fix, c copies command)"))
            .unwrap_or_default()
    } else {
        String::new()
    };
    f.render_widget(
        Paragraph::new(status).style(Style::default().fg(theme::WARN)),
        chunks[2],
    );

    draw_keybar(
        f,
        chunks[3],
        &[
            ("tab", "panel", KeyHit::Tab),
            ("↑↓", "move", KeyHit::None),
            ("enter", "select", KeyHit::Code('\r')),
            ("esc", "back", KeyHit::Esc),
        ],
        Some(hits),
    );

    // API key input overlay
    if let Some(engine_id) = &app.key_input_engine {
        let box_area = centered(area, 56, 3);
        f.render_widget(Clear, box_area);
        draw_input(
            f,
            box_area,
            &format!(
                "paste your {} API key",
                engine::label(engine_id)
            ),
            &"•".repeat(app.key_input.len()),
        );
    }

    // Typed-hotkey input overlay
    if app.hotkey_typing {
        let box_area = centered(area, 56, 3);
        f.render_widget(Clear, box_area);
        draw_input(
            f,
            box_area,
            "type your combo, e.g. ctrl+shift or cmd+shift+d",
            &app.key_input,
        );
    }

    // Right-click dropdown
    if let Some(dd) = &app.dropdown {
        let w = dd
            .items
            .iter()
            .map(|s| s.len() as u16)
            .max()
            .unwrap_or(8)
            .max(8)
            + 4;
        let h = dd.items.len() as u16 + 2;
        let x = dd.anchor.0.min(area.width.saturating_sub(w));
        let y = if dd.anchor.1 + h < area.height {
            dd.anchor.1 + 1
        } else {
            dd.anchor.1.saturating_sub(h)
        };
        // Clamped to the frame: Clear indexes the buffer directly and panics
        // on cells outside it, which a tall list in a short terminal reached.
        let popup = Rect { x, y, width: w, height: h }.intersection(area);
        f.render_widget(Clear, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(pixel::FRAME)
            .border_style(Style::default().fg(theme::ACCENT));
        let inner = block.inner(popup);
        f.render_widget(block, popup);
        let lines: Vec<Line> = dd
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let hovered = i == dd.hover;
                let style = if hovered {
                    Style::default()
                        .bg(theme::PANEL)
                        .fg(theme::TEXT)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme::TEXT)
                };
                Line::from(Span::styled(
                    format!("{}{item}", if hovered { "▸ " } else { "  " }),
                    style,
                ))
            })
            .collect();
        for (i, _) in dd.items.iter().enumerate().take(inner.height as usize) {
            hits.push((
                Rect {
                    x: inner.x,
                    y: inner.y + i as u16,
                    width: inner.width,
                    height: 1,
                },
                Hit::DropdownItem(i),
            ));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }
}

// ── shared bits ─────────────────────────────────────────────────────────────

/// Selectable list panel with optional mouse hit registration: each visible
/// main row registers a rect so hover moves the highlight and click selects.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_list(
    f: &mut Frame,
    area: Rect,
    title: &str,
    rows: &[(Line, Option<Line>)],
    selected: usize,
    focused: bool,
    hit: Option<(&mut Hits, &dyn Fn(usize) -> Hit)>,
    pal: &theme::Palette,
    pulse: f32,
) {
    // Focused panels breathe between accent and the theme's hot color.
    let breathe = ((anim_t() * 2.6).sin() * 0.5 + 0.5) * 0.55;
    let border_color = if focused {
        mix(theme::ACCENT, pal.hot(), breathe)
    } else {
        theme::PANEL
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(pixel::FRAME)
        .border_style(Style::default().fg(border_color))
        .title(pixel::chip(
            title,
            if focused { theme::ACCENT } else { theme::PANEL },
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines: Vec<Line> = Vec::new();
    let mut line_owner: Vec<Option<usize>> = Vec::new(); // row index per line
    let mut selected_line = 0usize;
    for (i, (main, detail)) in rows.iter().enumerate() {
        let is_sel = i == selected;
        if is_sel {
            selected_line = lines.len();
        }
        let style = if is_sel && focused {
            // Fresh selection flashes hot and settles back into the panel bar.
            Style::default()
                .bg(mix(theme::PANEL, pal.hot(), pulse * 0.55))
                .fg(if pulse > 0.5 { Color::Rgb(0x10, 0x10, 0x18) } else { theme::TEXT })
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::TEXT)
        };
        let mut spans = if is_sel && focused {
            vec![Span::styled("▸ ", Style::default().fg(pal.hot()))]
        } else {
            vec![Span::raw("  ")]
        };
        spans.extend(main.spans.iter().cloned());
        lines.push(Line::from(spans).style(style));
        line_owner.push(Some(i));
        if let Some(d) = detail {
            lines.push(d.clone());
            line_owner.push(Some(i)); // detail line clicks select the row too
        }
    }

    let height = inner.height as usize;
    let scroll = if height == 0 || selected_line < height {
        0
    } else {
        selected_line + 1 - height
    };

    if let Some((hits, hit_fn)) = hit {
        for (line_idx, owner) in line_owner.iter().enumerate() {
            let Some(row) = owner else { continue };
            if line_idx < scroll || line_idx - scroll >= height {
                continue;
            }
            let y = inner.y + (line_idx - scroll) as u16;
            hits.push((
                Rect {
                    x: inner.x,
                    y,
                    width: inner.width,
                    height: 1,
                },
                hit_fn(*row),
            ));
        }
    }

    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
}

/// What clicking a keybar chip should synthesize.
#[derive(Clone, Copy)]
pub(crate) enum KeyHit {
    Code(char),
    Tab,
    Esc,
    None,
}

pub(crate) fn draw_keybar(
    f: &mut Frame,
    area: Rect,
    keys: &[(&str, &str, KeyHit)],
    mut hits: Option<&mut Hits>,
) {
    use crossterm::event::KeyCode;
    let mut spans = vec![Span::raw(" ")];
    let mut x = area.x + 1;
    for (i, (key, action, hit)) in keys.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
            x += 3;
        }
        // ▐key▌ action: the key is a lit pixel cap, clickable as a whole.
        let chip_len = (key.chars().count() + 2 + 1 + action.chars().count()) as u16;
        if let Some(hits) = hits.as_deref_mut() {
            let code = match hit {
                KeyHit::Code('\r') => Some(KeyCode::Enter),
                KeyHit::Code(c) => Some(KeyCode::Char(*c)),
                KeyHit::Tab => Some(KeyCode::Tab),
                KeyHit::Esc => Some(KeyCode::Esc),
                KeyHit::None => None,
            };
            if let Some(code) = code {
                hits.push((
                    Rect {
                        x,
                        y: area.y,
                        width: chip_len,
                        height: 1,
                    },
                    Hit::Key(code),
                ));
            }
        }
        x += chip_len;
        spans.push(Span::styled("▐", Style::default().fg(theme::ACCENT)));
        spans.push(Span::styled(
            *key,
            Style::default()
                .fg(pixel::INK)
                .bg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled("▌", Style::default().fg(theme::ACCENT)));
        spans.push(Span::styled(
            format!(" {action}"),
            Style::default().fg(theme::DIM),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

pub(crate) fn draw_input(f: &mut Frame, area: Rect, title: &str, shown: &str) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(pixel::FRAME)
        .border_style(Style::default().fg(theme::ACCENT))
        .title(pixel::chip(title, theme::ACCENT));
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(shown.to_string(), Style::default().fg(theme::TEXT)),
            Span::styled("▏", Style::default().fg(theme::ACCENT)),
        ]))
        .block(block),
        area,
    );
}

pub(crate) fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}
