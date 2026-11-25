//! The two screens where you make wrat yours: the look picker with its live
//! preview, and transcript clean-up.

use super::{centered, chrome, draw_input, draw_list, Hits, KeyHit, ListRow};
use crate::app::{polish_trial_text, App, Hit, Screen};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Padding, Paragraph, Wrap};
use ratatui::Frame;

/// The settings list on the left, whatever it changes on the right (below
/// when narrow). Returns the right-hand area.
#[allow(clippy::too_many_arguments)]
fn layout(
    f: &mut Frame,
    app: &App,
    list_title: &str,
    rows: Vec<(&'static str, String)>,
    sel: usize,
    hit: &dyn Fn(usize) -> Hit,
    hint: &str,
    keys: &[(&str, &str, KeyHit)],
    hits: &mut Hits,
) -> Rect {
    let t = &app.theme();
    let status = Line::from(Span::styled(format!("theme {} ", t.name), t.muted()));
    let message = Line::from(Span::styled(hint.to_string(), t.muted()));
    let body = chrome(f, app, hits, status, Some(message), Some(keys));
    let n = rows.len() as u16 + 2;
    let parts = if body.width >= 88 {
        Layout::horizontal([Constraint::Length(36), Constraint::Min(30)]).split(body)
    } else {
        Layout::vertical([Constraint::Length(n.min(body.height / 2)), Constraint::Min(4)]).split(body)
    };
    let list: Vec<ListRow> = rows
        .into_iter()
        .enumerate()
        .map(|(i, (label, value))| {
            let value = if i == sel { format!("‹ {value} ›") } else { value };
            ListRow::new(vec![Span::styled(format!("{label:<15}"), t.muted()), Span::styled(value, t.value())])
        })
        .collect();
    draw_list(f, parts[0], t, list_title, list, sel, true, Some((hits, hit)));
    parts[1]
}

pub fn draw_look(f: &mut Frame, app: &App, hits: &mut Hits) {
    let enter = if app.screen == Screen::Look { "done" } else { "next" };
    let keys = [
        ("↑↓", "pick", KeyHit::None),
        ("←→", "change", KeyHit::None),
        ("p", "play done animation", KeyHit::Code('p')),
        ("b", "two sources", KeyHit::Code('b')),
        ("enter", enter, KeyHit::Code('\r')),
    ];
    let right = layout(f, app, "look", app.look_rows(), app.look_sel, &Hit::LookRow, app.look_hint(), &keys, hits);
    // The preview is the record screen itself, drawn into this rectangle.
    super::draw_record_in(f, right, app, None);
    if let Some(anim) = &app.look_finish {
        let secs = super::viz::FINISH_MS as f32 / 1000.0;
        let progress = (anim.started.elapsed().as_secs_f32() / secs).clamp(0.0, 1.0);
        super::viz::draw_finish(f, right, &app.palette(), progress, anim.fx, anim.seed);
    }
}

pub fn draw_polish(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    let keys = [
        ("↑↓", "pick", KeyHit::None),
        ("←→", "change", KeyHit::None),
        ("enter", "edit", KeyHit::Code('\r')),
        ("t", "try it", KeyHit::Code('t')),
        ("esc", "back", KeyHit::Esc),
    ];
    let right = layout(f, app, "clean-up", app.polish_rows(), app.polish_ui.sel, &Hit::PolishRow, app.polish_hint(), &keys, hits);
    let trial = app.polish_ui.trial.lock().ok().and_then(|t| t.clone());
    let after: Line = match (&trial, app.polish_ui.trying) {
        (Some(Ok(text)), _) => Line::from(Span::styled(text.clone(), t.text())),
        (Some(Err(e)), _) => Line::from(Span::styled(e.clone(), Style::default().fg(t.warn))),
        (None, true) => Line::from(Span::styled("running…", t.muted())),
        (None, false) => Line::from(vec![Span::styled("t", t.key()), Span::styled(" runs these settings on the sample", t.muted())]),
    };
    let label = |s: &'static str| Line::from(Span::styled(s, Style::default().fg(t.accent).add_modifier(Modifier::BOLD)));
    let lines = vec![
        label("sample"),
        Line::from(Span::styled(polish_trial_text(), t.muted())),
        Line::from(""),
        label("result"),
        after,
    ];
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(t.block("try it", false).padding(Padding::horizontal(1))),
        right,
    );
    if let Some(field) = app.polish_ui.typing {
        let title = match field {
            0 => "model name",
            1 => "your instructions",
            _ => "server URL",
        };
        let area = centered(f.area(), 70, 3);
        draw_input(f, area, t, title, &app.key_input);
    }
}
