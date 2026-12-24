mod look;
mod meeting;
mod onboard;
pub(crate) mod pixel;
mod spectrogram;
pub mod theme;
pub mod viz;

use crate::app::{App, Hit, Screen, VizMode, OPTION_COUNT};
use crate::config::Summary;
use crate::engine::{self, ModelStatus};
use crate::history;
use crate::ui::theme::{Heat, Theme};

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::symbols;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Bar, BarChart, BarGroup, Block, Cell, Clear, LineGauge, Paragraph, Row, Sparkline,
    SparklineBar, Table, TableState, Tabs, Wrap,
};
use ratatui::Frame;
use spectrogram::SpectrogramWidget;
use std::time::Instant;

type Hits = Vec<(Rect, Hit)>;

/// Seconds since the first frame, drives the one-shot animations without
/// threading state everywhere.
pub(crate) fn anim_t() -> f32 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// Blend two RGB colors; falls back to `a` for non-RGB colors.
pub(crate) fn mix(
    a: ratatui::style::Color,
    b: ratatui::style::Color,
    f: f32,
) -> ratatui::style::Color {
    use ratatui::style::Color;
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

pub fn draw(f: &mut Frame, app: &mut App) {
    let mut hits: Hits = Vec::new();
    let t = &app.theme();
    f.render_widget(
        Block::default().style(Style::default().bg(t.bg).fg(t.fg)),
        f.area(),
    );
    match app.screen {
        Screen::Record => draw_record(f, app, &mut hits),
        Screen::Transcribing => draw_transcribing(f, app, &mut hits),
        Screen::Result => draw_result(f, app, &mut hits),
        Screen::Settings => draw_settings(f, app, &mut hits),
        Screen::Tucked => draw_tucked(f, app, &mut hits),
        Screen::History => draw_history(f, app, &mut hits),
        Screen::Onboard => onboard::draw_onboard(f, app, &mut hits),
        Screen::Look => look::draw_look(f, app, &mut hits),
        Screen::Polish => look::draw_polish(f, app, &mut hits),
        Screen::Meeting => meeting::draw_meeting(f, app, &mut hits),
    }
    if app.help {
        draw_help(f, app);
        hits.clear();
    }
    if let Some(anim) = &app.finishing {
        let secs = viz::FINISH_MS as f32 / 1000.0;
        let progress = (anim.started.elapsed().as_secs_f32() / secs).clamp(0.0, 1.0);
        viz::draw_finish(f, f.area(), &app.palette(), progress, anim.fx, anim.seed);
        hits.clear();
    }
    if let Some(anim) = &app.exiting {
        let progress = (anim.started.elapsed().as_secs_f32() / 0.45).clamp(0.0, 1.0);
        viz::draw_exit(f, f.area(), &app.palette(), progress, anim.fx, anim.seed);
        hits.clear(); // no clicking mid-animation
    }
    app.hits = hits;
}

// ── chrome: top bar, message line, key bar ──────────────────────────────────

/// What clicking a key hint should synthesize.
#[derive(Clone, Copy)]
pub(crate) enum KeyHit {
    Code(char),
    Tab,
    Esc,
    None,
}

pub(crate) type Keys<'a> = &'a [(&'a str, &'a str, KeyHit)];

pub(crate) const TABS: [&str; 4] = ["record", "history", "settings", "look"];

/// The window's frame: tabs and status on top, the screen's body, an optional
/// message line, key hints at the bottom. Returns the body.
pub(crate) fn chrome(
    f: &mut Frame,
    app: &App,
    hits: &mut Hits,
    status: Line,
    message: Option<Line>,
    keys: Option<Keys>,
) -> Rect {
    let area = f.area();
    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(message.is_some() as u16),
        Constraint::Length(keys.is_some() as u16),
    ])
    .split(area);
    if app.screen == Screen::Onboard {
        top_bar(f, rows[0], app, hits, &["setup"], 0, status);
    } else {
        top_bar(f, rows[0], app, hits, &TABS, app.tab(), status);
    }
    if let Some(msg) = message {
        f.render_widget(
            Paragraph::new(msg),
            rows[2].inner(ratatui::layout::Margin::new(1, 0)),
        );
    }
    if let Some(keys) = keys {
        key_bar(
            f,
            rows[3],
            &app.theme(),
            keys,
            app.screen != Screen::Onboard,
            Some(hits),
        );
    }
    rows[1]
}

/// ` wrat  record │ history │ …            status `
pub(crate) fn top_bar(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    tabs: &[&str],
    selected: usize,
    status: Line,
) {
    let t = &app.theme();
    f.render_widget(Block::default().style(Style::default().bg(t.bar_bg)), area);
    let status_w = (status.width() as u16 + 1).min(area.width.saturating_sub(8));
    let cols = Layout::horizontal([
        Constraint::Length(6),
        Constraint::Fill(1),
        Constraint::Length(status_w),
    ])
    .split(area);
    f.render_widget(
        Paragraph::new(Span::styled(" wrat", t.text().add_modifier(Modifier::BOLD))),
        cols[0],
    );
    let titles: Vec<Line> = tabs.iter().map(|s| Line::from(*s)).collect();
    f.render_widget(
        Tabs::new(titles)
            .select(selected)
            .style(t.muted())
            .highlight_style(
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )
            .divider(Span::styled("│", Style::default().fg(t.border))),
        cols[1],
    );
    // Same arithmetic as `Tabs`: a space each side and a divider between.
    let mut x = cols[1].x;
    for (i, title) in tabs.iter().enumerate() {
        let w = title.chars().count() as u16 + 2;
        let rect = Rect {
            x,
            y: area.y,
            width: w,
            height: 1,
        }
        .intersection(cols[1]);
        if !rect.is_empty() && tabs.len() > 1 {
            hits.push((rect, Hit::Tab(i)));
        }
        x += w + 1;
    }
    f.render_widget(Paragraph::new(status).alignment(Alignment::Right), cols[2]);
}

/// `key action  key action  …`, as many as fit; the rest are one `?` away.
pub(crate) fn key_bar(
    f: &mut Frame,
    area: Rect,
    t: &Theme,
    keys: Keys,
    help: bool,
    mut hits: Option<&mut Hits>,
) {
    use crossterm::event::KeyCode;
    let mut spans = vec![Span::raw(" ")];
    let mut x = area.x + 1;
    let room = area.right().saturating_sub(10); // keep space for "? keys"
    for (i, (key, action, hit)) in keys.iter().enumerate() {
        let w = (key.chars().count() + 1 + action.chars().count()) as u16;
        let gap = if i > 0 { 2 } else { 0 };
        if x + gap + w > room {
            break;
        }
        if gap > 0 {
            spans.push(Span::raw("  "));
            x += gap;
        }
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
                        width: w,
                        height: 1,
                    },
                    Hit::Key(code),
                ));
            }
        }
        x += w;
        spans.push(Span::styled(*key, t.key()));
        spans.push(Span::styled(format!(" {action}"), t.muted()));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
    if help {
        let hint = Line::from(vec![
            Span::styled("?", t.key()),
            Span::styled(" keys ", t.muted()),
        ]);
        f.render_widget(Paragraph::new(hint).alignment(Alignment::Right), area);
    }
}

/// A text-entry popup in the middle of `area`.
pub(crate) fn draw_input(f: &mut Frame, area: Rect, t: &Theme, title: &str, shown: &str) {
    f.render_widget(Clear, area);
    let block = t.block(title, true).style(Style::default().bg(t.bg));
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(shown.to_string(), t.text()),
            Span::styled("▏", Style::default().fg(t.accent)),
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

/// `label  value` pairs as a two-column table.
pub(crate) fn facts<'a>(t: &Theme, rows: Vec<(&'a str, String)>, label_w: u16) -> Table<'a> {
    let rows: Vec<Row> = rows
        .into_iter()
        .map(|(k, v)| {
            Row::new(vec![
                Cell::from(Span::styled(k, t.muted())),
                Cell::from(Span::styled(v, t.text())),
            ])
        })
        .collect();
    Table::new(rows, [Constraint::Length(label_w), Constraint::Fill(1)]).column_spacing(1)
}

fn mmss(secs: f32) -> String {
    let s = secs.max(0.0) as u32;
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// Loudness as dBFS for the readouts.
fn db(level: f32) -> String {
    if level < 0.001 {
        "-inf dB".into()
    } else {
        format!("{:.0} dB", 20.0 * level.log10())
    }
}

fn short_model(app: &App) -> String {
    let id = app.cfg.model_for(&app.cfg.engine);
    id.rsplit('/').next().unwrap_or(&id).to_string()
}

fn source_name(app: &App) -> &'static str {
    match app.source_label() {
        "system" => "system audio",
        "mic+sys" => "mic + system",
        _ => "microphone",
    }
}

// ── record ──────────────────────────────────────────────────────────────────

pub(crate) fn record_keys(app: &App) -> Vec<(&'static str, &'static str, KeyHit)> {
    let mut keys = if app.recording() {
        let mut keys = vec![("enter", "transcribe", KeyHit::Code('\r'))];
        if app.clean_key() {
            keys.push((
                "c",
                if app.marked() { "unmark" } else { "clean" },
                KeyHit::Code('c'),
            ));
        }
        keys
    } else {
        vec![("r", "record", KeyHit::Code('r'))]
    };
    if app.two_panes() {
        keys.push(("tab", "graph", KeyHit::Tab));
    }
    keys.extend([
        ("v", "view", KeyHit::Code('v')),
        ("t", "theme", KeyHit::Code('t')),
        ("l", "look", KeyHit::Code('l')),
        ("h", "history", KeyHit::Code('h')),
        ("s", "settings", KeyHit::Code('s')),
        ("q", "quit", KeyHit::Code('q')),
    ]);
    keys
}

fn record_status(app: &App) -> Line<'static> {
    let t = &app.theme();
    let mut spans = Vec::new();
    if app.recording() {
        spans.push(Span::styled("● ", Style::default().fg(t.err)));
        spans.push(Span::styled(
            "REC",
            Style::default().fg(t.err).add_modifier(Modifier::BOLD),
        ));
        if app.cfg.look.clock != "off" {
            spans.push(Span::styled(
                format!(" {}", mmss(app.rec_seconds)),
                t.text().add_modifier(Modifier::BOLD),
            ));
        }
        if app.noting() {
            spans.push(Span::styled(
                "  note",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
        }
        if app.locked() {
            spans.push(Span::styled(
                "  locked",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
        }
        if app.marked() {
            spans.push(Span::styled(
                "  clean",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
        } else if app.recording() && app.clean_key() {
            spans.push(Span::styled("  as said", t.muted()));
        }
    } else {
        spans.push(Span::styled("○ stopped", t.muted()));
    }
    spans.push(Span::styled(
        format!("  {} ", app.source_label()),
        t.muted(),
    ));
    Line::from(spans)
}

fn draw_record(f: &mut Frame, app: &App, hits: &mut Hits) {
    let message = record_message(app);
    let keys = record_keys(app);
    let body = chrome(
        f,
        app,
        hits,
        record_status(app),
        message,
        app.cfg.look.keys.then_some(&keys[..]),
    );
    draw_record_in(f, body, app, Some(hits));
}

/// A problem worth a line under the graph, if there is one.
fn record_message(app: &App) -> Option<Line<'static>> {
    let t = &app.theme();
    let (color, text) = if let Some(e) = app.capture_error.as_deref() {
        (t.warn, e.to_string())
    } else if let Some(why) = app.engine_missing.as_deref() {
        (
            t.warn,
            format!(
                "{} unavailable: {why} (s opens settings)",
                engine::label(&app.cfg.engine)
            ),
        )
    } else if app.locked() {
        return Some(Line::from(vec![
            Span::styled(
                "locked ",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled("hands-free, the next press of the hotkey stops", t.muted()),
        ]));
    } else if app.accessibility_hint {
        (
            t.warn,
            "placing the window on the second display needs Accessibility for Terminal: System Settings > Privacy & Security > Accessibility"
                .to_string(),
        )
    } else {
        return None;
    };
    Some(Line::from(Span::styled(text, Style::default().fg(color))))
}

/// The record screen's body in any rectangle: the real one fills the window,
/// the look screen draws the very same thing as its preview (and passes no
/// hits, since a preview isn't clickable). Everything optional follows
/// `cfg.look`.
pub(crate) fn draw_record_in(f: &mut Frame, area: Rect, app: &App, hits: Option<&mut Hits>) {
    let look = &app.cfg.look;
    let wants_side = look.meter || look.info || look.clock == "big";
    let side_w = match area.width {
        w if w >= 100 => 32,
        w if w >= 70 => 26,
        _ => 0,
    };
    let (main, side) = if wants_side && side_w > 0 && area.height >= 8 {
        let cols =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(side_w)]).split(area);
        (cols[0], Some(cols[1]))
    } else {
        (area, None)
    };
    let main = if app.shows_live() && main.height >= 12 {
        // Three lines of words, one in a low window.
        let words = if main.height >= 18 { 5 } else { 3 };
        let rows = Layout::vertical([Constraint::Min(1), Constraint::Length(words)]).split(main);
        draw_words(f, rows[1], app);
        rows[0]
    } else {
        main
    };
    draw_graphs(f, main, app, side.is_none() && look.meter, hits);
    if let Some(side) = side {
        draw_sidebar(f, side, app);
    }
}

/// The words so far, the last lines of them; what may still change is dim.
fn draw_words(f: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme();
    let block = t
        .block("words", false)
        .padding(ratatui::widgets::Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let mut lines = wrap_two(
        (&app.live_text.settled, t.text()),
        (&app.live_text.tentative, t.muted()),
        inner.width as usize,
    );
    let over = lines.len().saturating_sub(inner.height as usize);
    lines.drain(..over);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Two texts in two styles as one paragraph, wrapped at `width`. A word wider
/// than a line (a language without spaces, a long name) breaks where it must.
fn wrap_two(first: (&str, Style), second: (&str, Style), width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = vec![Line::default()];
    let mut used = 0usize;
    if width == 0 {
        return Vec::new();
    }
    for (text, style) in [first, second] {
        for word in text.split_whitespace() {
            let w = Span::raw(word).width();
            let gap = usize::from(used > 0);
            if used > 0 && used + gap + w > width && w <= width {
                lines.push(Line::default());
                used = 0;
            } else if gap > 0 {
                if let Some(line) = lines.last_mut() {
                    line.push_span(Span::raw(" "));
                }
                used += 1;
            }
            let mut piece = String::new();
            for c in word.chars() {
                let cw = Span::raw(c.to_string()).width();
                if used + cw > width {
                    if let Some(line) = lines.last_mut() {
                        line.push_span(Span::styled(std::mem::take(&mut piece), style));
                    }
                    lines.push(Line::default());
                    used = 0;
                }
                piece.push(c);
                used += cw;
            }
            if let Some(line) = lines.last_mut() {
                line.push_span(Span::styled(piece, style));
            }
        }
    }
    lines
}

/// One graph, or mic and system as two, each in its own panel.
fn draw_graphs(
    f: &mut Frame,
    area: Rect,
    app: &App,
    inline_meter: bool,
    mut hits: Option<&mut Hits>,
) {
    let t = &app.theme();
    let two = app.two_panes();
    let panes: Vec<Rect> = if two {
        let side = match app.cfg.look.split.as_str() {
            "side" => true,
            "stacked" => false,
            _ => area.width >= 90 && area.width as f32 / area.height.max(1) as f32 > 2.6,
        };
        let layout = if side {
            Layout::horizontal([Constraint::Fill(1); 2])
        } else {
            Layout::vertical([Constraint::Fill(1); 2])
        };
        layout.split(area).to_vec()
    } else {
        vec![area]
    };
    for (pane, rect) in panes.into_iter().enumerate() {
        let label = if two {
            app.pane_label(pane)
        } else if app.track_labels().len() == 2 {
            "mic + system"
        } else {
            match app.source_label() {
                "system" => "system",
                _ => "mic",
            }
        };
        let tint = if label == "system" {
            t.system
        } else {
            t.accent
        };
        let focused = two && app.pane == pane;
        let title = format!("{label} · {}", app.viz_modes[pane].name());
        let scene = &app.scenes[pane];
        let mut block = t.block(&title, focused).title(
            Line::from(Span::styled(format!(" {} ", db(scene.level)), t.muted())).right_aligned(),
        );
        if focused {
            block = block.border_style(Style::default().fg(tint));
        }
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let graph = if inline_meter && inner.height > 4 {
            let rows = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
            level_gauge(f, rows[1], t, "", scene.level);
            rows[0]
        } else {
            inner
        };
        render_viz(f, graph, app, pane);
        if let Some(hits) = hits.as_deref_mut() {
            hits.push((rect, Hit::Viz(pane)));
        }
    }
}

fn render_viz(f: &mut Frame, area: Rect, app: &App, pane: usize) {
    let s = &app.scenes[pane];
    let pal = &app.palette();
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
    app.theme().clear_floor(f.buffer_mut(), area);
}

/// `label ━━━━━━━━━──── -12 dB`
pub(crate) fn level_gauge(f: &mut Frame, area: Rect, t: &Theme, label: &str, level: f32) {
    let level = level.clamp(0.0, 1.0);
    let readout = format!("{label}{:>7}", db(level));
    f.render_widget(
        LineGauge::default()
            .ratio(level as f64)
            .label(Span::styled(readout, t.muted()))
            .line_set(symbols::line::THICK)
            .filled_style(Style::default().fg(theme::level_color(t, level)))
            .unfilled_style(Style::default().fg(t.border)),
        area,
    );
}

/// Time, level, loudness history, spectrum and the take's facts.
fn draw_sidebar(f: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme();
    let look = &app.cfg.look;
    let tracks = if app.two_panes() { 2 } else { 1 };
    let info_rows = 5u16;
    let mut parts: Vec<(Constraint, &str)> = Vec::new();
    if look.clock == "big" {
        parts.push((Constraint::Length(pixel::BIG_H + 2), "time"));
    }
    if look.meter {
        parts.push((Constraint::Length(tracks + 2), "level"));
        parts.push((Constraint::Min(4), "loudness"));
        // The spectrum gets a panel when the window is tall enough for both.
        let used: u16 = (pixel::BIG_H + 2) * (look.clock == "big") as u16
            + tracks
            + 2
            + (info_rows + 2) * look.info as u16;
        if area.height >= used + 14 {
            parts.push((Constraint::Length(8), "spectrum"));
        }
    }
    if look.info {
        parts.push((Constraint::Length(info_rows + 2), "take"));
    }
    if !look.meter {
        // Nothing stretches: keep the panels at the top, not floating apart.
        parts.push((Constraint::Fill(1), ""));
    }
    let rects = Layout::vertical(parts.iter().map(|(c, _)| *c)).split(area);
    for ((_, what), rect) in parts.iter().zip(rects.iter()) {
        let rect = *rect;
        match *what {
            "time" => {
                let block = t.block("time", false);
                let inner = block.inner(rect);
                f.render_widget(block, rect);
                let clock = mmss(app.rec_seconds);
                let x = inner.x + inner.width.saturating_sub(pixel::big_width(&clock)) / 2;
                let color = if app.recording() { t.fg } else { t.dim };
                pixel::draw_big(f.buffer_mut(), x, inner.y, &clock, |_| color);
                // Kept inside the panel when it is narrower than the digits.
                let _ = inner;
            }
            "level" => {
                let block = t.block("level", false);
                let inner = block.inner(rect);
                f.render_widget(block, rect);
                for pane in 0..tracks.min(inner.height) {
                    let label = if tracks == 2 {
                        format!("{:<4}", short_label(app.pane_label(pane as usize)))
                    } else {
                        String::new()
                    };
                    let row = Rect {
                        y: inner.y + pane,
                        height: 1,
                        ..inner
                    };
                    level_gauge(f, row, t, &label, app.scenes[pane as usize].level);
                }
            }
            "loudness" => {
                let block = t
                    .block("loudness", false)
                    .title(Line::from(Span::styled(" 8 s ", t.muted())).right_aligned());
                let inner = block.inner(rect);
                f.render_widget(block, rect);
                let rows: Vec<Rect> = if tracks == 2 {
                    Layout::vertical([Constraint::Fill(1); 2])
                        .split(inner)
                        .to_vec()
                } else {
                    vec![inner]
                };
                for (pane, row) in rows.into_iter().enumerate() {
                    let tint = if pane == 1 { t.system } else { t.accent };
                    let trace = &app.levels[pane];
                    let n = (row.width as usize).min(trace.len());
                    let data: Vec<SparklineBar> = trace
                        .iter()
                        .skip(trace.len() - n)
                        .map(|v| SparklineBar::from((v.clamp(0.0, 1.0).sqrt() * 100.0) as u64))
                        .collect();
                    f.render_widget(
                        Sparkline::default()
                            .data(data)
                            .max(100)
                            .style(Style::default().fg(tint)),
                        row,
                    );
                }
            }
            "spectrum" => {
                let block = t
                    .block("spectrum", false)
                    .title(Line::from(Span::styled(" 40 Hz–12 kHz ", t.muted())).right_aligned());
                let inner = block.inner(rect);
                f.render_widget(block, rect);
                let scene = &app.scenes[app.pane.min(1)];
                let n = inner.width.div_ceil(2).max(1) as usize;
                let bands = &scene.bands;
                let bars: Vec<Bar> = (0..n)
                    .map(|i| {
                        let lo = i * bands.len() / n;
                        let hi = ((i + 1) * bands.len() / n).max(lo + 1);
                        let v = bands[lo..hi.min(bands.len())]
                            .iter()
                            .copied()
                            .fold(0.0f32, f32::max);
                        Bar::default()
                            .value((v.clamp(0.0, 1.0) * 100.0) as u64)
                            .text_value(String::new())
                            .style(
                                Style::default()
                                    .fg(app.palette().heat(0.45 + 0.5 * i as f32 / n as f32)),
                            )
                    })
                    .collect();
                f.render_widget(
                    BarChart::default()
                        .data(BarGroup::default().bars(&bars))
                        .bar_width(1)
                        .bar_gap(1)
                        .max(100),
                    inner,
                );
            }
            "take" => {
                let block = t.block("take", false);
                let inner = block.inner(rect);
                f.render_widget(block, rect);
                let input = app.input_name().unwrap_or("none").to_string();
                let rows = vec![
                    ("source", source_name(app).to_string()),
                    ("input", input),
                    ("engine", engine::label(&app.cfg.engine).to_string()),
                    ("model", short_model(app)),
                    ("language", app.cfg.language_label().to_string()),
                ];
                f.render_widget(facts(t, rows, 8), inner);
            }
            _ => {}
        }
    }
}

fn short_label(label: &str) -> &str {
    match label {
        "system" => "sys",
        other => other,
    }
}

// ── transcribing ────────────────────────────────────────────────────────────

fn draw_transcribing(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    let elapsed = app
        .transcribe_started
        .map(|s| s.elapsed().as_secs_f32())
        .unwrap_or(0.0);
    let spin = theme::SPINNER[(elapsed * 12.0) as usize % theme::SPINNER.len()];
    let polishing =
        app.job_stage.load(std::sync::atomic::Ordering::Relaxed) == crate::app::STAGE_POLISHING;
    let doing = if polishing {
        "cleaning up"
    } else if app.current_file.is_some() {
        "transcribing file"
    } else {
        "transcribing"
    };
    let status = Line::from(vec![
        Span::styled(format!("{spin} "), Style::default().fg(t.accent)),
        Span::styled(doing, t.text().add_modifier(Modifier::BOLD)),
        Span::styled(format!(" {elapsed:.1}s "), t.muted()),
    ]);
    let keys = [("q", "cancel", KeyHit::Code('q'))];
    let body = chrome(f, app, hits, status, None, Some(&keys));
    let (main, side) = if body.width >= 70 {
        let cols = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(if body.width >= 100 { 32 } else { 26 }),
        ])
        .split(body);
        (cols[0], Some(cols[1]))
    } else {
        (body, None)
    };
    let title = match &app.current_file {
        Some((name, ..)) => name.clone(),
        None => format!("take · {}", mmss(app.rec_seconds)),
    };
    let block = t.block(&title, false).title(
        Line::from(Span::styled(
            format!(" {doing} "),
            Style::default().fg(t.accent),
        ))
        .right_aligned(),
    );
    let inner = block.inner(main);
    f.render_widget(block, main);
    f.render_widget(
        SpectrogramWidget {
            spectro: &app.scenes[0].spectro,
            palette: &app.palette(),
            dim: true,
        },
        inner,
    );
    t.clear_floor(f.buffer_mut(), inner);

    if let Some(side) = side {
        let block = t.block("job", true);
        let inner = block.inner(side);
        f.render_widget(block, side);
        let mut rows = Vec::new();
        if let Some((name, i, total)) = &app.current_file {
            rows.push(("file", name.clone()));
            if *total > 1 {
                rows.push(("queue", format!("{i} of {total}")));
            }
        } else {
            rows.push(("length", mmss(app.rec_seconds)));
        }
        rows.push(("engine", engine::label(&app.cfg.engine).to_string()));
        rows.push(("model", short_model(app)));
        rows.push(("elapsed", format!("{elapsed:.1} s")));
        let n = rows.len() as u16;
        let parts = Layout::vertical([
            Constraint::Length(n),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(inner);
        f.render_widget(facts(t, rows, 8), parts[0]);
        let step = |done: bool, now: bool, label: &str| {
            let (mark, style) = if done {
                ("✓", Style::default().fg(t.ok))
            } else if now {
                (spin, Style::default().fg(t.accent))
            } else {
                ("·", t.muted())
            };
            Line::from(vec![
                Span::styled(format!("{mark} "), style),
                Span::styled(label.to_string(), if now { t.text() } else { t.muted() }),
            ])
        };
        let steps = vec![
            step(true, false, "recorded"),
            step(polishing, !polishing, "transcribe"),
            step(false, polishing, "clean up"),
            step(false, false, "copy"),
        ];
        f.render_widget(Paragraph::new(steps), parts[2]);
    }
}

// ── result ──────────────────────────────────────────────────────────────────

fn take_facts(app: &App) -> Vec<(&'static str, String)> {
    let mut rows = vec![("length", mmss(app.rec_seconds))];
    if let Some(text) = &app.transcript {
        let words = text.split_whitespace().count();
        rows.push(("words", words.to_string()));
        if app.rec_seconds > 1.0 {
            rows.push((
                "pace",
                format!("{:.0} wpm", words as f32 * 60.0 / app.rec_seconds),
            ));
        }
    }
    rows.push(("engine", engine::label(&app.cfg.engine).to_string()));
    rows.push(("model", short_model(app)));
    if let Some(took) = app.transcribe_took {
        rows.push(("took", format!("{:.1} s", took.as_secs_f32())));
    }
    rows.push((
        "clean-up",
        if app.raw_transcript.is_some() {
            "on".into()
        } else {
            "off".into()
        },
    ));
    rows
}

fn draw_result(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    let status = if app.error.is_some() {
        Line::from(Span::styled(
            "✗ failed ",
            Style::default().fg(t.err).add_modifier(Modifier::BOLD),
        ))
    } else {
        Line::from(Span::styled(
            if app.noted.is_some() {
                "✓ noted "
            } else {
                "✓ copied "
            },
            Style::default().fg(t.ok).add_modifier(Modifier::BOLD),
        ))
    };
    let message = app
        .soft_warning
        .as_deref()
        .map(|w| Line::from(Span::styled(w.to_string(), Style::default().fg(t.warn))));
    let mut keys = vec![
        ("enter", "quit", KeyHit::Code('\r')),
        ("r", "record again", KeyHit::Code('r')),
        ("c", "copy", KeyHit::Code('c')),
    ];
    if app.raw_transcript.is_some() {
        keys.push(("u", "original", KeyHit::Code('u')));
    }
    keys.extend([
        ("h", "history", KeyHit::Code('h')),
        ("s", "settings", KeyHit::Code('s')),
    ]);
    let body = chrome(f, app, hits, status, message, Some(&keys));
    draw_transcript(f, body, app, false);
}

/// The transcript (or the error) with the take's facts beside it.
fn draw_transcript(f: &mut Frame, area: Rect, app: &App, resting: bool) {
    let t = &app.theme();
    let (main, side) = if area.width >= 70 && app.error.is_none() {
        let cols = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(if area.width >= 100 { 32 } else { 26 }),
        ])
        .split(area);
        (cols[0], Some(cols[1]))
    } else {
        (area, None)
    };
    let noted = app
        .noted
        .as_deref()
        .map(|p| format!(" in {} ", crate::media::file_name(p)));
    let (title, tag, edge) = match &app.error {
        Some(_) => (
            "error",
            Span::styled(" not copied ", Style::default().fg(t.err)),
            Some(t.err),
        ),
        None if resting => (
            "last take",
            Span::styled(
                noted.unwrap_or_else(|| " in the clipboard ".into()),
                t.muted(),
            ),
            None,
        ),
        None => (
            "transcript",
            Span::styled(
                noted.unwrap_or_else(|| " copied to clipboard ".into()),
                Style::default().fg(t.ok),
            ),
            None,
        ),
    };
    let mut block = t.block(title, false).title(Line::from(tag).right_aligned());
    if let Some(edge) = edge {
        block = block.border_style(Style::default().fg(edge));
    }
    if side.is_none() && app.error.is_none() {
        let words = app
            .transcript
            .as_ref()
            .map(|s| s.split_whitespace().count())
            .unwrap_or(0);
        block = block.title_bottom(Line::from(Span::styled(
            format!(
                " {} · {words} words · {} ",
                mmss(app.rec_seconds),
                engine::label(&app.cfg.engine)
            ),
            t.muted(),
        )));
    }
    let body = match (&app.error, &app.transcript) {
        (Some(e), _) => Paragraph::new(e.clone()).style(Style::default().fg(t.err)),
        (None, Some(text)) => {
            Paragraph::new(text.clone()).style(if resting { t.muted() } else { t.text() })
        }
        (None, None) => Paragraph::new("no transcript").style(t.muted()),
    };
    f.render_widget(
        body.wrap(Wrap { trim: false })
            .block(block.padding(ratatui::widgets::Padding::horizontal(1))),
        main,
    );
    if let Some(side) = side {
        let block = t.block("take", false);
        let inner = block.inner(side);
        f.render_widget(block, side);
        f.render_widget(facts(t, take_facts(app), 8), inner);
    }
}

// ── tucked (post-transcription rest) ────────────────────────────────────────

/// The resting state: the transcript is copied and waiting. One tap of the
/// hotkey (or enter) and it wakes into a fresh recording. The terminal window
/// is never resized, only its contents get quiet.
fn draw_tucked(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    // Clicking anywhere in the window starts a new recording (the tabs and
    // keys, registered later, still win where they are).
    hits.push((f.area(), Hit::Key(crossterm::event::KeyCode::Enter)));
    let status = Line::from(vec![
        Span::styled(
            if app.noted.is_some() {
                "✓ noted"
            } else {
                "✓ copied"
            },
            Style::default().fg(t.ok),
        ),
        Span::styled("  idle ", t.muted()),
    ]);
    let message = Line::from(Span::styled(
        "enter or the hotkey starts the next take",
        t.muted(),
    ));
    let keys = [
        ("enter", "record", KeyHit::Code('\r')),
        ("h", "history", KeyHit::Code('h')),
        ("s", "settings", KeyHit::Code('s')),
        ("q", "quit", KeyHit::Code('q')),
    ];
    let body = chrome(f, app, hits, status, Some(message), Some(&keys));
    draw_transcript(f, body, app, true);
}

// ── history ─────────────────────────────────────────────────────────────────

fn draw_history(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    let total = app.history.len();
    let status = Line::from(Span::styled(
        format!("{total} transcript{} ", if total == 1 { "" } else { "s" }),
        t.muted(),
    ));
    let copied = app
        .copied_at
        .map(|c| c.elapsed().as_secs_f32() < 2.0)
        .unwrap_or(false);
    let message = if app.rewriting() {
        Some(Line::from(vec![
            Span::styled(
                theme::SPINNER[(anim_t() * 12.0) as usize % theme::SPINNER.len()],
                Style::default().fg(t.accent),
            ),
            Span::styled(" rewriting", t.text()),
        ]))
    } else if let Some(note) = &app.history_note {
        Some(Line::from(Span::styled(note.clone(), t.text())))
    } else {
        copied.then(|| {
            Line::from(Span::styled(
                "copied to clipboard",
                Style::default().fg(t.ok),
            ))
        })
    };
    let keys: Keys = if app.history_searching {
        &[
            ("enter", "done", KeyHit::None),
            ("esc", "clear", KeyHit::None),
        ]
    } else {
        &[
            ("/", "search", KeyHit::Code('/')),
            ("↑↓", "browse", KeyHit::None),
            ("enter", "copy", KeyHit::Code('\r')),
            ("r", "rewrite", KeyHit::Code('r')),
            ("o", "open audio", KeyHit::Code('o')),
            ("d", "delete", KeyHit::Code('d')),
            ("esc", "back", KeyHit::Esc),
        ]
    };
    let body = chrome(f, app, hits, status, message, Some(keys));
    let rows = Layout::vertical([Constraint::Length(3), Constraint::Min(4)]).split(body);

    // Search field.
    let block = t.block("search", app.history_searching).title(
        Line::from(Span::styled(
            format!(" {} of {total} ", app.history_view.len()),
            t.muted(),
        ))
        .right_aligned(),
    );
    let field = if app.history_query.is_empty() && !app.history_searching {
        Line::from(vec![
            Span::styled("/", t.key()),
            Span::styled(" to search: words in any order, \"a phrase\"", t.muted()),
        ])
    } else {
        let mut spans = vec![Span::styled(app.history_query.clone(), t.text())];
        if app.history_searching {
            spans.push(Span::styled("▏", Style::default().fg(t.accent)));
        }
        Line::from(spans)
    };
    f.render_widget(Paragraph::new(field).block(block), rows[0]);

    let wide = rows[1].width >= 90;
    let parts = if wide {
        Layout::horizontal([Constraint::Percentage(46), Constraint::Percentage(54)]).split(rows[1])
    } else {
        Layout::vertical([Constraint::Fill(3), Constraint::Fill(2)]).split(rows[1])
    };

    let list_block = t.block("transcripts", !app.history_searching);
    if app.history_view.is_empty() {
        let text = if total == 0 {
            vec![
                Line::from(Span::styled("no transcripts yet", t.text())),
                Line::from(Span::styled(
                    format!("recordings: {}", history::recordings_dir().display()),
                    t.muted(),
                )),
            ]
        } else {
            vec![Line::from(Span::styled("nothing matches", t.text()))]
        };
        f.render_widget(
            Paragraph::new(text)
                .block(list_block.padding(ratatui::widgets::Padding::horizontal(1))),
            parts[0],
        );
    } else {
        let inner = list_block.inner(parts[0]);
        let header =
            Row::new(vec!["when", "words", "text"]).style(t.muted().add_modifier(Modifier::BOLD));
        let rows_data: Vec<Row> = app
            .history_view
            .iter()
            .filter_map(|&i| app.history.get(i))
            .map(|e| {
                let words = e.text.split_whitespace().count();
                let title = match e.source_file() {
                    Some(file) => format!("{file}: {}", e.title()),
                    None => e.title(),
                };
                Row::new(vec![
                    Cell::from(Span::styled(relative_time(e.timestamp), t.muted())),
                    Cell::from(
                        Line::from(Span::styled(words.to_string(), t.value())).right_aligned(),
                    ),
                    Cell::from(title),
                ])
            })
            .collect();
        let table = Table::new(
            rows_data,
            [
                Constraint::Length(8),
                Constraint::Length(5),
                Constraint::Fill(1),
            ],
        )
        .header(header)
        .column_spacing(2)
        .style(t.text())
        .row_highlight_style(t.selected().add_modifier(Modifier::BOLD))
        .block(list_block);
        let mut state = TableState::default().with_selected(Some(app.history_sel));
        f.render_stateful_widget(table, parts[0], &mut state);
        let offset = state.offset();
        for row in 0..inner.height.saturating_sub(1) {
            let i = offset + row as usize;
            if i >= app.history_view.len() {
                break;
            }
            hits.push((
                Rect {
                    x: inner.x,
                    y: inner.y + 1 + row,
                    width: inner.width,
                    height: 1,
                },
                Hit::HistoryRow(i),
            ));
        }
    }

    // The selected transcript, matches marked.
    let detail = t.block("transcript", false);
    if let Some((_, entry)) = app.history_selected() {
        let model = entry
            .model
            .rsplit('/')
            .next()
            .unwrap_or(&entry.model)
            .to_string();
        let meta = format!(
            " {} · {} · {model} ",
            relative_time(entry.timestamp),
            if entry.engine.is_empty() {
                "?"
            } else {
                engine::label(&entry.engine)
            },
        );
        let mut block = detail.title(Line::from(Span::styled(meta, t.muted())).right_aligned());
        if entry.audio.is_some() {
            block = block.title_bottom(
                Line::from(Span::styled(" audio kept, o opens it ", t.muted())).right_aligned(),
            );
        }
        let query = wrat_core::search::Query::parse(&app.history_query);
        let mut spans = Vec::new();
        let mut at = 0;
        for r in query.highlights(&entry.text) {
            if r.start > at {
                spans.push(Span::styled(entry.text[at..r.start].to_string(), t.text()));
            }
            spans.push(Span::styled(
                entry.text[r.start..r.end].to_string(),
                Style::default()
                    .fg(t.sel_fg)
                    .bg(t.sel_bg)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            ));
            at = r.end;
        }
        if at < entry.text.len() {
            spans.push(Span::styled(entry.text[at..].to_string(), t.text()));
        }
        f.render_widget(
            Paragraph::new(Line::from(spans))
                .wrap(Wrap { trim: false })
                .block(block.padding(ratatui::widgets::Padding::horizontal(1))),
            parts[1],
        );
    } else {
        f.render_widget(detail, parts[1]);
    }
    if let Some(text) = &app.rewrite.typing {
        let skip = text.chars().count().saturating_sub(56);
        let shown: String = text.chars().skip(skip).collect();
        draw_input(f, centered(body, 60, 3), t, "what to change", &shown);
    }
    if let Some(at) = app.rewrite.pick {
        let styles = wrat_core::polish::STYLE_LABELS;
        let area = centered(body, 62, styles.len() as u16 + 3);
        f.render_widget(Clear, area);
        let rows = styles
            .iter()
            .map(|s| (s.name, s.blurb))
            .chain([("Other", "Type what to change")])
            .map(|(name, blurb)| {
                Row::new(vec![
                    Cell::from(Span::styled(name, t.text())),
                    Cell::from(Span::styled(blurb, t.muted())),
                ])
            });
        let table = Table::new(rows, [Constraint::Length(8), Constraint::Fill(1)])
            .column_spacing(2)
            .row_highlight_style(t.selected().add_modifier(Modifier::BOLD))
            .block(
                t.block("rewrite as", true)
                    .style(Style::default().bg(t.bg))
                    .padding(ratatui::widgets::Padding::horizontal(1)),
            );
        let mut state = TableState::default().with_selected(Some(at));
        f.render_stateful_widget(table, area, &mut state);
    }
}

/// "3m ago", "2h ago", "5d ago", "3w ago".
fn relative_time(ts: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(ts);
    let diff = now.saturating_sub(ts);
    match diff {
        0..=59 => "now".to_string(),
        60..=3599 => format!("{}m ago", diff / 60),
        3600..=86399 => format!("{}h ago", diff / 3600),
        86400..=604799 => format!("{}d ago", diff / 86400),
        _ => format!("{}w ago", diff / 604800),
    }
}

// ── settings ────────────────────────────────────────────────────────────────

/// A row of a list panel: text on the left, an optional tag on the right.
pub(crate) struct ListRow<'a> {
    pub left: Vec<Span<'a>>,
    pub right: Option<Span<'a>>,
}

impl<'a> ListRow<'a> {
    pub fn new(left: Vec<Span<'a>>) -> Self {
        ListRow { left, right: None }
    }
    pub fn tag(mut self, right: Span<'a>) -> Self {
        self.right = Some(right);
        self
    }
}

/// A list panel. Each visible row registers a hit, so hover moves the
/// highlight and a click selects.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_list<'a>(
    f: &mut Frame,
    area: Rect,
    t: &Theme,
    title: &str,
    rows: Vec<ListRow<'a>>,
    selected: usize,
    focused: bool,
    hit: Option<(&mut Hits, &dyn Fn(usize) -> Hit)>,
) {
    let block = t.block(title, focused);
    let inner = block.inner(area);
    f.render_widget(block, area);
    draw_rows(f, inner, t, rows, selected, focused, hit);
}

/// The rows of a list panel, without its frame.
pub(crate) fn draw_rows<'a>(
    f: &mut Frame,
    inner: Rect,
    t: &Theme,
    rows: Vec<ListRow<'a>>,
    selected: usize,
    focused: bool,
    hit: Option<(&mut Hits, &dyn Fn(usize) -> Hit)>,
) {
    let height = inner.height as usize;
    if height == 0 {
        return;
    }
    let scroll = if selected < height {
        0
    } else {
        selected + 1 - height
    };
    let mut hits = hit;
    for (i, row) in rows.into_iter().enumerate().skip(scroll).take(height) {
        let y = inner.y + (i - scroll) as u16;
        let rect = Rect {
            x: inner.x,
            y,
            width: inner.width,
            height: 1,
        };
        let is_sel = i == selected;
        let base = if is_sel && focused {
            t.selected()
        } else if is_sel {
            t.text().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        f.render_widget(Block::default().style(base), rect);
        // On the selection bar every span takes the bar's ink, or a dim
        // label would vanish into it.
        let ink = |span: Span<'a>| {
            if is_sel && focused {
                span.patch_style(Style::default().fg(t.sel_fg))
            } else {
                span
            }
        };
        let mut left = vec![Span::raw(" ")];
        left.extend(row.left.into_iter().map(ink));
        let row = ListRow {
            left: Vec::new(),
            right: row.right.map(ink),
        };
        let right_w = row
            .right
            .as_ref()
            .map(|s| s.width() as u16 + 1)
            .unwrap_or(0);
        let cols =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_w)]).split(rect);
        f.render_widget(Paragraph::new(Line::from(left)).style(base), cols[0]);
        if let Some(right) = row.right {
            f.render_widget(
                Paragraph::new(Line::from(vec![right, Span::raw(" ")]))
                    .alignment(Alignment::Right)
                    .style(base),
                cols[1],
            );
        }
        if let Some((hits, hit_fn)) = hits.as_mut() {
            hits.push((rect, hit_fn(i)));
        }
    }
}

/// The model library of the current engine, for settings and setup: each
/// model with its size, whether it is here, the one recommended for this
/// machine marked; under the list, the selected model's facts, or the
/// download in flight as a gauge. The title carries what models take on disk.
pub(crate) fn draw_models(
    f: &mut Frame,
    area: Rect,
    app: &App,
    sel: usize,
    focused: bool,
    hit: Option<(&mut Hits, &dyn Fn(usize) -> Hit)>,
) {
    use crate::engine::library::{self, State};
    let t = &app.theme();
    let s = &app.settings;
    let mut block = t.block("model", focused);
    if !s.library.is_empty() && s.disk > 0 {
        block = block.title(
            Line::from(Span::styled(
                format!(" {} on disk ", library::size(s.disk)),
                t.muted(),
            ))
            .right_aligned(),
        );
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let footer = if inner.height >= 3 { 1 } else { 0 };
    let parts = Layout::vertical([Constraint::Min(1), Constraint::Length(footer)]).split(inner);
    let wide = inner.width >= 56;
    let in_use = app.cfg.model_for(&app.cfg.engine);
    let download = app.download.as_ref().filter(|d| d.engine == app.cfg.engine);
    let name_w = s
        .models
        .iter()
        .map(|m| m.label.chars().count())
        .max()
        .unwrap_or(0);
    let rows: Vec<ListRow> = s
        .models
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let lib = s.library.get(i);
            let active = m.id == in_use;
            let (mark, mark_color) = match (lib.map(|l| &l.state), &m.status) {
                (Some(State::Ready { .. }), _) | (None, ModelStatus::Installed) => ("●", t.ok),
                (Some(State::ByTool), _) | (None, ModelStatus::AutoDownload) => ("◌", t.dim),
                (None, ModelStatus::Cloud) => ("●", t.value),
                _ => ("○", t.dim),
            };
            let name = if active {
                t.value().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            // Names padded to one width, so sizes and marks line up.
            let label = if wide {
                format!("{:<name_w$}", m.label)
            } else {
                m.label.clone()
            };
            let mut left = vec![
                Span::styled(format!("{mark} "), Style::default().fg(mark_color)),
                Span::styled(label, name),
            ];
            match lib {
                Some(l) if wide => left.push(Span::styled(
                    format!(" {:>7}", library::size(l.bytes)),
                    t.muted(),
                )),
                None if wide => left.push(Span::styled(format!("  {}", m.detail), t.muted())),
                _ => {}
            }
            if !s.recommended.is_empty() && m.id == s.recommended {
                left.push(Span::styled(
                    if wide { "  recommended" } else { " rec" },
                    Style::default().fg(t.accent),
                ));
            }
            let tag = match download.filter(|d| d.model_id == m.id) {
                Some(dl) => Span::styled(
                    dl.progress()
                        .map(|p| format!("{:>3.0}%", p * 100.0))
                        .unwrap_or_else(|| "starting".into()),
                    Style::default().fg(t.warn),
                ),
                None if active => Span::styled("in use", t.value()),
                None => match (lib.map(|l| &l.state), &m.status) {
                    (Some(State::Ready { .. }), _) | (None, ModelStatus::Installed) => {
                        Span::styled("on disk", Style::default().fg(t.ok))
                    }
                    (Some(State::ByTool), _) | (None, ModelStatus::AutoDownload) => {
                        Span::styled("first use", t.muted())
                    }
                    (None, ModelStatus::Cloud) => Span::styled("api", t.muted()),
                    _ => Span::styled("not here", t.muted()),
                },
            };
            ListRow::new(left).tag(tag)
        })
        .collect();
    draw_rows(f, parts[0], t, rows, sel, focused, hit);
    if footer == 0 {
        return;
    }
    let line = parts[1];
    if let Some(dl) = download {
        let p = dl.progress().unwrap_or(0.0);
        let total = dl.total.load(std::sync::atomic::Ordering::Relaxed);
        let got = dl.received.load(std::sync::atomic::Ordering::Relaxed);
        let what = crate::app::short_id(&dl.model_id);
        let label = if dl.cancelled() {
            format!("{what} cancelling ")
        } else if total > 0 {
            format!(
                "{what} {:>3.0}% {}/{} ",
                p * 100.0,
                library::size(got),
                library::size(total)
            )
        } else {
            format!("{what} starting ")
        };
        f.render_widget(
            LineGauge::default()
                .ratio(p)
                .label(Span::styled(label, t.text()))
                .line_set(symbols::line::THICK)
                .filled_style(Style::default().fg(t.accent))
                .unfilled_style(Style::default().fg(t.border)),
            line,
        );
        return;
    }
    let text = match (s.models.get(sel), s.library.get(sel)) {
        (_, Some(l)) if s.confirm_delete.as_deref() == Some(l.id.as_str()) => {
            Line::from(Span::styled(
                format!("x again deletes {}, any other key keeps it", l.label),
                Style::default().fg(t.warn),
            ))
        }
        (_, Some(l)) => {
            let mut spans = vec![Span::styled(l.summary(), t.muted())];
            if l.id == s.recommended {
                spans.push(Span::styled(
                    " · suits this machine",
                    Style::default().fg(t.accent),
                ));
            }
            Line::from(spans)
        }
        (Some(m), None) => Line::from(Span::styled(m.detail.clone(), t.muted())),
        _ => Line::from(""),
    };
    f.render_widget(Paragraph::new(text), line);
}

/// The options panel's rows: (label, value).
fn option_rows(app: &App) -> Vec<(&'static str, String)> {
    let on = |b: bool| if b { "on" } else { "off" }.to_string();
    let key = |k: &Option<String>| k.clone().unwrap_or_else(|| "none".into());
    let rows = vec![
        (
            "record",
            match app.cfg.source() {
                "desktop" => "system audio".into(),
                "both" => "mic + system".into(),
                _ => "microphone".to_string(),
            },
        ),
        ("language", app.cfg.language_label().to_string()),
        ("quit after copy", on(app.cfg.quit_after_copy)),
        ("keep recordings", on(app.cfg.keep_recordings)),
        ("view", app.viz_modes[0].name().into()),
        ("theme", theme::label(app.theme().name).into()),
        ("surprise me", on(app.cfg.randomize)),
        ("done animation", app.cfg.finish_label().into()),
        ("hotkey", key(&app.cfg.hotkey)),
        ("system hotkey", key(&app.cfg.hotkey_desktop)),
        ("mix hotkey", key(&app.cfg.hotkey_both)),
        (
            "push to talk",
            if app.cfg.push_to_talk() {
                "hold"
            } else {
                "off"
            }
            .into(),
        ),
        ("hands-free lock", on(app.cfg.double_tap_lock)),
        ("command hotkey", key(&app.cfg.hotkey_command)),
        ("auto paste", on(app.cfg.auto_paste)),
        ("look", "open".into()),
        (
            "clean-up",
            if app.cfg.polish.backend.is_empty() && !app.cfg.polish.fillers {
                "off"
            } else {
                "on"
            }
            .into(),
        ),
        (
            "mic + system",
            if app.cfg.desk.split {
                "two graphs"
            } else {
                "one graph"
            }
            .into(),
        ),
        ("live words", on(app.cfg.live_words)),
        ("voice edits", on(app.cfg.commands.on)),
        ("say \"send it\"", on(app.cfg.commands.send)),
        ("note hotkey", key(&app.cfg.hotkey_note)),
        ("notes file", {
            let path = &app.cfg.notes.path;
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            name.to_string()
        }),
        ("paste last", key(&app.cfg.hotkey_paste_last)),
        ("meeting hotkey", key(&app.cfg.hotkey_meeting)),
        ("meetings folder", {
            let dir = app.cfg.meetings.dir.trim_end_matches(['/', '\\']);
            dir.rsplit(['/', '\\']).next().unwrap_or(dir).to_string()
        }),
        (
            "meeting summary",
            match app.cfg.meetings.summary {
                Summary::Local => "local",
                Summary::Always => "always",
                Summary::Off => "off",
            }
            .into(),
        ),
    ];
    debug_assert_eq!(rows.len(), OPTION_COUNT);
    rows
}

fn draw_settings(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    let s = &app.settings;
    let message =
        settings_message(app).map(|m| Line::from(Span::styled(m, Style::default().fg(t.warn))));
    let mut keys = vec![
        ("tab", "panel", KeyHit::Tab),
        ("↑↓", "move", KeyHit::None),
        ("enter", "select", KeyHit::Code('\r')),
    ];
    if app.download.is_some() {
        keys.push(("c", "cancel download", KeyHit::Code('c')));
    }
    if s.panel == 1 && !s.library.is_empty() {
        keys.extend([
            ("d", "download", KeyHit::Code('d')),
            ("x", "delete", KeyHit::Code('x')),
        ]);
    }
    keys.push(("esc", "back", KeyHit::Esc));
    let status = Line::from(Span::styled(
        format!("{} · {} ", engine::label(&app.cfg.engine), short_model(app)),
        t.muted(),
    ));
    let body = chrome(f, app, hits, status, message, Some(&keys));

    // engine | model | microphone | options when there is room; otherwise the
    // three lists share a column beside the options.
    let opt_w = 36.min(body.width);
    let rects: [Rect; 4] = if body.width >= 130 {
        let c = Layout::horizontal([
            Constraint::Length(30),
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Length(opt_w),
        ])
        .split(body);
        [c[0], c[1], c[2], c[3]]
    } else if body.width >= 72 {
        let c = Layout::horizontal([Constraint::Fill(1), Constraint::Length(opt_w)]).split(body);
        // The panel in use gets the room: the engine list shrinks while the
        // model library or the microphones have the focus.
        let engines =
            (s.engines.len() as u16 + 2).min(c[0].height / if s.panel == 0 { 2 } else { 3 });
        let l = Layout::vertical([
            Constraint::Length(engines),
            Constraint::Fill(3),
            Constraint::Fill(if s.panel == 2 { 3 } else { 2 }),
        ])
        .split(c[0]);
        [l[0], l[1], l[2], c[1]]
    } else {
        let l = Layout::vertical([Constraint::Fill(1); 4]).split(body);
        [l[0], l[1], l[2], l[3]]
    };

    let engine_rows: Vec<ListRow> = s
        .engines
        .iter()
        .map(|row| {
            let (mark, color) = match row.available {
                Ok(()) => ("●", t.ok),
                Err(_) => ("○", t.dim),
            };
            let active = row.id == app.cfg.engine;
            let kind = if engine::is_cloud(&row.id) {
                "cloud"
            } else {
                "local"
            };
            let name = if active {
                t.value().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            ListRow::new(vec![
                Span::styled(format!("{mark} "), Style::default().fg(color)),
                Span::styled(row.label.clone(), name),
            ])
            .tag(Span::styled(
                if active { "in use" } else { kind },
                if active { t.value() } else { t.muted() },
            ))
        })
        .collect();
    draw_list(
        f,
        rects[0],
        t,
        "engine",
        engine_rows,
        s.engine_idx,
        s.panel == 0,
        Some((hits, &|row| Hit::SettingsRow { panel: 0, row })),
    );

    draw_models(
        f,
        rects[1],
        app,
        s.model_idx,
        s.panel == 1,
        Some((hits, &|row| Hit::SettingsRow { panel: 1, row })),
    );

    let device_rows: Vec<ListRow> = if s.devices.is_empty() {
        vec![ListRow::new(vec![Span::styled(
            "no input devices",
            t.muted(),
        )])]
    } else {
        s.devices
            .iter()
            .map(|d| {
                let active = app.cfg.device.as_deref() == Some(d.as_str());
                let row = ListRow::new(vec![Span::styled(
                    d.clone(),
                    if active {
                        t.value().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    },
                )]);
                if active {
                    row.tag(Span::styled("in use", t.value()))
                } else {
                    row
                }
            })
            .collect()
    };
    draw_list(
        f,
        rects[2],
        t,
        "microphone",
        device_rows,
        s.device_idx,
        s.panel == 2,
        Some((hits, &|row| Hit::SettingsRow { panel: 2, row })),
    );

    let options: Vec<ListRow> = option_rows(app)
        .into_iter()
        .map(|(label, value)| {
            ListRow::new(vec![
                Span::styled(format!("{label:<16}"), t.muted()),
                Span::styled(value, t.value()),
            ])
        })
        .collect();
    draw_list(
        f,
        rects[3],
        t,
        "options",
        options,
        s.option_idx,
        s.panel == 3,
        Some((hits, &|row| Hit::SettingsRow { panel: 3, row })),
    );

    let area = f.area();
    if let Some(engine_id) = &app.key_input_engine {
        draw_input(
            f,
            centered(area, 60, 3),
            t,
            &format!("{} API key", engine::label(engine_id)),
            &"•".repeat(app.key_input.len()),
        );
    }
    if let Some(what) = app.text_input {
        // The end of a long path is what is being typed.
        let room = 56;
        let skip = app.key_input.chars().count().saturating_sub(room);
        let shown: String = app.key_input.chars().skip(skip).collect();
        draw_input(f, centered(area, 60, 3), t, what.title(), &shown);
    }
    if app.hotkey_typing {
        draw_input(
            f,
            centered(area, 60, 3),
            t,
            "combo, e.g. ctrl+shift or cmd+shift+d",
            &app.key_input,
        );
    }

    // Right-click dropdown.
    if let Some(dd) = &app.dropdown {
        let w = dd
            .items
            .iter()
            .map(|s| s.chars().count() as u16)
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
        let popup = Rect {
            x,
            y,
            width: w,
            height: h,
        }
        .intersection(area);
        f.render_widget(Clear, popup);
        let block = t.block("", true).style(Style::default().bg(t.bg));
        let inner = block.inner(popup);
        f.render_widget(block, popup);
        for (i, item) in dd.items.iter().enumerate().take(inner.height as usize) {
            let rect = Rect {
                x: inner.x,
                y: inner.y + i as u16,
                width: inner.width,
                height: 1,
            };
            let style = if i == dd.hover {
                t.selected()
            } else {
                t.text()
            };
            f.render_widget(Paragraph::new(format!(" {item}")).style(style), rect);
            hits.push((rect, Hit::DropdownItem(i)));
        }
    }
}

fn settings_message(app: &App) -> Option<String> {
    let s = &app.settings;
    let text = if app.hotkey_capture {
        "press a combo, or hold modifiers together and let go · t types one · x removes it · esc cancels".to_string()
    } else if app.hotkey_typing {
        "type the combo and press enter · esc cancels".to_string()
    } else if let Some(dl) = app.download.as_ref().filter(|d| d.engine != app.cfg.engine) {
        // The gauge is in the model panel of its own engine; elsewhere, a line.
        let p = dl.progress().unwrap_or(0.0);
        format!(
            "downloading {} for {}, {:.0}% · c cancels",
            crate::app::short_id(&dl.model_id),
            engine::label(&dl.engine),
            p * 100.0
        )
    } else if !s.status.is_empty() {
        s.status.clone()
    } else if s.panel == 0 {
        s.engines
            .get(s.engine_idx)
            .and_then(|r| r.available.as_ref().err())
            .map(|hint| format!("{hint} · enter sets it up, c copies the command"))?
    } else {
        return None;
    };
    Some(text)
}

// ── help ────────────────────────────────────────────────────────────────────

/// Every key of the current screen, including the ones the bar has no room for.
fn help_rows(app: &App) -> Vec<(&'static str, &'static str)> {
    let mut rows: Vec<(&str, &str)> = match app.screen {
        Screen::Record => {
            let mut r = vec![
                ("enter, space", "stop and transcribe"),
                ("r", "record again (when stopped)"),
            ];
            if app.clean_key() {
                r.push(("c", "clean up this take, again to paste it as said"));
            }
            if app.two_panes() {
                r.push(("tab", "pick a graph"));
            }
            r.extend([
                ("v", "next view for the graph"),
                ("t", "next theme"),
                ("l", "look: what this screen shows"),
                ("h", "history"),
                ("s", "settings"),
            ]);
            if cfg!(target_os = "macos") {
                r.push(("g", "system audio permission"));
            }
            r.extend([
                ("q, esc", "quit"),
                ("click graph", "next view"),
                ("scroll", "next theme"),
            ]);
            if app.cfg.double_tap_lock {
                r.push(("hotkey", "held: let go, tap again to lock hands-free"));
            }
            if app.cfg.commands.on {
                r.push(("say", "new line, new paragraph, scratch that"));
            }
            r
        }
        Screen::Result | Screen::Tucked => vec![
            (
                "enter",
                if app.screen == Screen::Tucked {
                    "record again"
                } else {
                    "quit"
                },
            ),
            ("r", "record again"),
            ("c", "copy again"),
            ("u", "swap cleaned and original text"),
            ("h", "history"),
            ("s", "settings"),
            ("q, esc", "quit"),
        ],
        Screen::History => vec![
            ("/", "search: any order, \"phrase\", typos forgiven"),
            ("↑↓, j k", "browse"),
            ("enter, c", "copy the transcript"),
            ("r", "rewrite it in a style, or with an instruction"),
            ("u", "undo the rewrite, or show the words as they were said"),
            ("o", "open its audio, or the recordings folder"),
            ("d", "delete the entry"),
            ("esc", "clear the search, then back"),
        ],
        Screen::Settings => vec![
            ("tab, ←→", "next panel"),
            ("↑↓, j k", "move"),
            ("enter", "select, toggle, or set up"),
            ("c", "engine: copy its install command"),
            ("d", "model: download it"),
            ("x, x", "model: delete it from disk"),
            ("c", "model: cancel the download"),
            ("right click", "pick an option from a list"),
            ("esc, s", "back"),
        ],
        Screen::Look => vec![
            ("↑↓", "pick a row"),
            ("←→, space", "change it"),
            ("p", "play the done animation"),
            ("b", "preview two sources"),
            ("enter, esc", "done"),
        ],
        Screen::Polish if app.polish_ui.list_focus => {
            let mut r = vec![
                ("↑↓, j k", "pick an entry"),
                ("a", "add one"),
                ("enter, e", "edit it"),
                ("d, delete", "remove it"),
            ];
            if app.polish_list() == Some(crate::app::ListKind::Apps) {
                r.extend([
                    ("←→", "its style"),
                    ("t", "its language"),
                    ("tab", "complete an app's name"),
                ]);
            }
            r.extend([
                ("i", "import from a file"),
                ("x", "export to a file"),
                ("esc", "back to the rows"),
            ]);
            r
        }
        Screen::Polish => vec![
            ("↑↓", "pick a row"),
            ("←→", "change it"),
            ("enter", "edit text, or open the list"),
            ("t", "try it on a sample"),
            ("esc", "back"),
        ],
        Screen::Transcribing => vec![("q, esc", "cancel and quit")],
        Screen::Onboard => vec![],
        Screen::Meeting => vec![
            ("enter", "finish and write it up"),
            ("p, space", "pause, go on"),
            ("q, esc", "quit, the audio is kept"),
            ("m", "new meeting (when written)"),
            ("o", "open the file (when written)"),
        ],
    };
    rows.extend([("ctrl+c", "quit at once"), ("?", "this list")]);
    rows
}

fn draw_help(f: &mut Frame, app: &App) {
    let t = &app.theme();
    let rows = help_rows(app);
    let area = centered(f.area(), 60, rows.len() as u16 + 4);
    f.render_widget(Clear, area);
    let block = t
        .block("keys", true)
        .title(Line::from(Span::styled(" any key closes ", t.muted())).right_aligned())
        .style(Style::default().bg(t.bg))
        .padding(ratatui::widgets::Padding::new(1, 1, 1, 0));
    let table_rows: Vec<Row> = rows
        .into_iter()
        .map(|(k, v)| {
            Row::new(vec![
                Cell::from(Span::styled(k, t.key())),
                Cell::from(Span::styled(v, t.text())),
            ])
        })
        .collect();
    f.render_widget(
        Table::new(table_rows, [Constraint::Length(13), Constraint::Fill(1)])
            .column_spacing(2)
            .block(block),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_texts_wrap_as_one_paragraph() {
        let (a, b) = (
            Style::default(),
            Style::default().add_modifier(Modifier::DIM),
        );
        let shown = |first: &str, second: &str, w: usize| {
            wrap_two((first, a), (second, b), w)
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shown("the train was late", "so we wait", 12),
            ["the train", "was late so", "we wait"]
        );
        // No spaces to break at, two columns a letter.
        assert_eq!(shown("", "今日は良い天気", 6), ["今日は", "良い天", "気"]);
        assert_eq!(shown("", "", 10), [""]);
        assert!(shown("word", "", 0).is_empty());
        let dim = &wrap_two(("a", a), ("b", b), 9)[0];
        assert_eq!(dim.spans.last().unwrap().style, b);
    }
}
