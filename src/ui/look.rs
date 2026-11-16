//! The two screens where you make wrat yours: the look picker with its live
//! preview, and transcript clean-up.

use super::{draw_input, draw_keybar, draw_list, draw_title, pixel, theme, title_rows, Hits, KeyHit};
use crate::app::{polish_trial_text, App, Hit};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

fn rows_to_lines(rows: Vec<(&'static str, String)>) -> Vec<(Line<'static>, Option<Line<'static>>)> {
    rows.into_iter()
        .map(|(label, value)| {
            (
                Line::from(vec![
                    Span::styled(format!("{label}: "), Style::default().fg(theme::DIM)),
                    Span::styled(value, Style::default().fg(theme::ACCENT)),
                ]),
                None,
            )
        })
        .collect()
}

/// Title, list on the left, a framed area on the right (stacked when narrow).
/// Returns the right-hand area.
#[allow(clippy::too_many_arguments)]
fn layout(
    f: &mut Frame,
    app: &App,
    title: &str,
    list_title: &str,
    rows: Vec<(&'static str, String)>,
    sel: usize,
    hit: &dyn Fn(usize) -> Hit,
    hint: &str,
    keys: &[(&str, &str, KeyHit)],
    hits: &mut Hits,
) -> Rect {
    let area = f.area();
    let chunks = Layout::vertical([
        Constraint::Length(title_rows(area)),
        Constraint::Min(6),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);
    draw_title(f, chunks[0], app, title, "");
    let n = rows.len() as u16 + 2;
    let parts = if area.width >= 88 {
        Layout::horizontal([Constraint::Length(38), Constraint::Min(30)]).split(chunks[1])
    } else {
        Layout::vertical([Constraint::Length(n), Constraint::Min(4)]).split(chunks[1])
    };
    draw_list(
        f,
        parts[0],
        list_title,
        &rows_to_lines(rows),
        sel,
        true,
        Some((hits, hit)),
        app.palette(),
        app.pulse_level(),
    );
    f.render_widget(
        Paragraph::new(format!(" {hint}")).style(Style::default().fg(theme::TEXT)),
        chunks[2],
    );
    draw_keybar(f, chunks[3], keys, Some(hits));
    parts[1]
}

pub fn draw_look(f: &mut Frame, app: &App, hits: &mut Hits) {
    let enter = if app.screen == crate::app::Screen::Look { "done" } else { "next" };
    let keys = [
        ("↑↓", "pick", KeyHit::None),
        ("←→", "change", KeyHit::None),
        ("p", "play done animation", KeyHit::Code('p')),
        ("b", "try two sources", KeyHit::Code('b')),
        ("enter", enter, KeyHit::Code('\r')),
    ];
    let right = layout(
        f,
        app,
        "your look",
        "make it yours",
        app.look_rows(),
        app.look_sel,
        &Hit::LookRow,
        app.look_hint(),
        &keys,
        hits,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(pixel::FRAME)
        .border_style(Style::default().fg(theme::PANEL))
        .title(pixel::chip("live preview", theme::PANEL));
    let inner = block.inner(right);
    f.render_widget(block, right);
    super::draw_record_in(f, inner, app, None);
    if let Some(anim) = &app.look_finish {
        let secs = super::viz::FINISH_MS as f32 / 1000.0;
        let progress = (anim.started.elapsed().as_secs_f32() / secs).clamp(0.0, 1.0);
        super::viz::draw_finish(f, inner, app.palette(), progress, anim.fx, anim.seed);
    }
}

pub fn draw_polish(f: &mut Frame, app: &App, hits: &mut Hits) {
    let keys = [
        ("↑↓", "pick", KeyHit::None),
        ("←→", "change", KeyHit::None),
        ("enter", "edit", KeyHit::Code('\r')),
        ("t", "try it", KeyHit::Code('t')),
        ("esc", "back", KeyHit::Esc),
    ];
    let right = layout(
        f,
        app,
        "clean-up",
        "after each take",
        app.polish_rows(),
        app.polish_ui.sel,
        &Hit::PolishRow,
        app.polish_hint(),
        &keys,
        hits,
    );
    let trial = app.polish_ui.trial.lock().ok().and_then(|t| t.clone());
    let after: Line = match (&trial, app.polish_ui.trying) {
        (Some(Ok(text)), _) => Line::from(Span::styled(text.clone(), Style::default().fg(theme::TEXT))),
        (Some(Err(e)), _) => Line::from(Span::styled(e.clone(), Style::default().fg(theme::WARN))),
        (None, true) => Line::from(Span::styled("thinking…", Style::default().fg(theme::DIM))),
        (None, false) => Line::from(Span::styled("press t to try your settings", Style::default().fg(theme::DIM))),
    };
    let label = |t: &'static str| {
        Line::from(Span::styled(t, Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD)))
    };
    let lines = vec![
        label("what you said"),
        Line::from(Span::styled(polish_trial_text(), Style::default().fg(theme::DIM))),
        Line::from(""),
        label("what lands in your clipboard"),
        after,
    ];
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::default()
                .borders(Borders::ALL)
                .border_set(pixel::FRAME)
                .border_style(Style::default().fg(theme::PANEL))
                .title(pixel::chip("try it", theme::PANEL)),
        ),
        right,
    );
    if let Some(field) = app.polish_ui.typing {
        let title = match field {
            0 => "model name",
            1 => "your instructions",
            _ => "server URL",
        };
        let area = super::centered(f.area(), 70.min(f.area().width), 3);
        f.render_widget(Clear, area);
        draw_input(f, area, title, &app.key_input);
    }
}
