//! The two screens where you make wrat yours: the look picker with its live
//! preview, and transcript clean-up.

use super::{centered, chrome, draw_input, draw_list, Hits, KeyHit, ListRow};
use crate::app::{
    polish_trial_text, rule_language, rule_style, App, Hit, InputFor, ListKind, Screen,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Padding, Paragraph, Row, Table, TableState, Wrap};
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
    focused: bool,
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
        Layout::vertical([
            Constraint::Length(n.min(body.height / 2)),
            Constraint::Min(4),
        ])
        .split(body)
    };
    let list: Vec<ListRow> = rows
        .into_iter()
        .enumerate()
        .map(|(i, (label, value))| {
            let value = if i == sel && focused {
                format!("‹ {value} ›")
            } else {
                value
            };
            ListRow::new(vec![
                Span::styled(format!("{label:<15}"), t.muted()),
                Span::styled(value, t.value()),
            ])
        })
        .collect();
    draw_list(
        f,
        parts[0],
        t,
        list_title,
        list,
        sel,
        focused,
        Some((hits, hit)),
    );
    parts[1]
}

pub fn draw_look(f: &mut Frame, app: &App, hits: &mut Hits) {
    let enter = if app.screen == Screen::Look {
        "done"
    } else {
        "next"
    };
    let keys = [
        ("↑↓", "pick", KeyHit::None),
        ("←→", "change", KeyHit::None),
        ("p", "play done animation", KeyHit::Code('p')),
        ("b", "two sources", KeyHit::Code('b')),
        ("enter", enter, KeyHit::Code('\r')),
    ];
    let right = layout(
        f,
        app,
        "look",
        app.look_rows(),
        app.look_sel,
        &Hit::LookRow,
        true,
        app.look_hint(),
        &keys,
        hits,
    );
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
    let list = app.polish_list();
    let keys: Vec<(&str, &str, KeyHit)> = if app
        .polish_ui
        .input
        .as_ref()
        .is_some_and(|i| i.what == InputFor::App)
    {
        vec![
            ("enter", "add", KeyHit::Code('\r')),
            ("tab", "complete", KeyHit::Tab),
            ("esc", "cancel", KeyHit::Esc),
        ]
    } else if app.polish_ui.input.is_some() {
        vec![
            ("enter", "save", KeyHit::Code('\r')),
            ("esc", "cancel", KeyHit::Esc),
        ]
    } else if app.polish_ui.list_focus {
        let mut keys = vec![
            ("↑↓", "pick", KeyHit::None),
            ("a", "add", KeyHit::Code('a')),
            ("enter", "edit", KeyHit::Code('\r')),
        ];
        if list == Some(ListKind::Apps) {
            keys.extend([
                ("←→", "style", KeyHit::None),
                ("t", "language", KeyHit::Code('t')),
            ]);
        }
        keys.extend([
            ("d", "remove", KeyHit::Code('d')),
            ("i", "import", KeyHit::Code('i')),
            ("x", "export", KeyHit::Code('x')),
            ("esc", "back", KeyHit::Esc),
        ]);
        keys
    } else {
        vec![
            ("↑↓", "pick", KeyHit::None),
            ("←→", "change", KeyHit::None),
            (
                "enter",
                if list.is_some() { "edit list" } else { "edit" },
                KeyHit::Code('\r'),
            ),
            ("t", "try it", KeyHit::Code('t')),
            ("esc", "back", KeyHit::Esc),
        ]
    };
    let note = app.polish_ui.note.clone();
    let hint = note.as_deref().unwrap_or_else(|| app.polish_hint());
    let right = layout(
        f,
        app,
        "clean-up",
        app.polish_rows(),
        app.polish_ui.sel,
        &Hit::PolishRow,
        !app.polish_ui.list_focus,
        hint,
        &keys,
        hits,
    );
    if let Some(kind) = list {
        draw_list_editor(f, right, app, kind, hits);
    } else {
        draw_trial(f, right, app);
    }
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

/// "try it": the sample, and what these settings make of it.
fn draw_trial(f: &mut Frame, right: Rect, app: &App) {
    let t = &app.theme();
    let trial = app.polish_ui.trial.lock().ok().and_then(|t| t.clone());
    let after: Line = match (&trial, app.polish_ui.trying) {
        (Some(Ok(text)), _) => Line::from(Span::styled(text.clone(), t.text())),
        (Some(Err(e)), _) => Line::from(Span::styled(e.clone(), Style::default().fg(t.warn))),
        (None, true) => Line::from(Span::styled("running…", t.muted())),
        (None, false) => Line::from(vec![
            Span::styled("t", t.key()),
            Span::styled(" runs these settings on the sample", t.muted()),
        ]),
    };
    let label = |s: &'static str| {
        Line::from(Span::styled(
            s,
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        ))
    };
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
}

/// One of the three lists as a table, its selected entry marked, and the
/// input line under it while something is being typed.
fn draw_list_editor(f: &mut Frame, area: Rect, app: &App, kind: ListKind, hits: &mut Hits) {
    let t = &app.theme();
    let focused = app.polish_ui.list_focus;
    let p = &app.cfg.polish;
    let n = app.list_len(kind);
    let unit = match (kind, n) {
        (ListKind::Words, 1) => "word",
        (ListKind::Words, _) => "words",
        (ListKind::Replacements, 1) => "phrase",
        (ListKind::Replacements, _) => "phrases",
        (ListKind::Apps, 1) => "app",
        (ListKind::Apps, _) => "apps",
    };
    let block = t
        .block(kind.title(), focused)
        .title(Line::from(Span::styled(format!(" {n} {unit} "), t.muted())).right_aligned());
    let inner = block.inner(area);
    f.render_widget(block, area);
    let input = app.polish_ui.input.as_ref().filter(|i| i.kind == kind);
    // The input line, under a rule, while something is typed.
    let foot = if input.is_some() && inner.height >= 4 {
        2
    } else {
        0
    };
    let parts = Layout::vertical([Constraint::Min(1), Constraint::Length(foot)]).split(inner);
    let table_area = parts[0];

    let (header, widths, rows): (Vec<&str>, Vec<Constraint>, Vec<Row>) = match kind {
        ListKind::Words => (
            vec!["word or name"],
            vec![Constraint::Fill(1)],
            p.dictionary
                .iter()
                .map(|w| Row::new(vec![Cell::from(w.clone())]))
                .collect(),
        ),
        ListKind::Replacements => (
            vec!["you say", "it becomes"],
            vec![Constraint::Fill(2), Constraint::Fill(3)],
            p.replacements
                .iter()
                .map(|r| {
                    Row::new(vec![
                        Cell::from(r.say.clone()),
                        Cell::from(Span::styled(r.text.replace('\n', " ⏎ "), t.value())),
                    ])
                })
                .collect(),
        ),
        ListKind::Apps => (
            vec!["app", "style", "language", "instructions"],
            vec![
                Constraint::Fill(2),
                Constraint::Length(8),
                Constraint::Length(10),
                Constraint::Fill(3),
            ],
            p.apps
                .iter()
                .map(|r| {
                    let name = if r.name.is_empty() {
                        r.app.clone()
                    } else {
                        r.name.clone()
                    };
                    let muted_if = |v: &str, s: String| {
                        if v.is_empty() {
                            Span::styled(s, t.muted())
                        } else {
                            Span::styled(s, t.value())
                        }
                    };
                    Row::new(vec![
                        Cell::from(name),
                        Cell::from(muted_if(&r.style, rule_style(r).to_string())),
                        Cell::from(muted_if(&r.translate, rule_language(r).to_string())),
                        Cell::from(Span::styled(
                            if r.instructions.is_empty() {
                                "none".to_string()
                            } else {
                                r.instructions.clone()
                            },
                            if r.instructions.is_empty() {
                                t.muted()
                            } else {
                                t.text()
                            },
                        )),
                    ])
                })
                .collect(),
        ),
    };
    if rows.is_empty() {
        let first = match kind {
            ListKind::Words => "no words yet: names, brands, jargon the speech model gets wrong",
            ListKind::Replacements => "no replacements yet: say \"my link\", get your calendar URL",
            ListKind::Apps => "no rules yet: Mail can be formal, Slack casual, your editor code",
        };
        let lines = vec![
            Line::from(Span::styled(first, t.muted())),
            Line::from(vec![
                Span::styled("a", t.key()),
                Span::styled(" adds one, ", t.muted()),
                Span::styled("i", t.key()),
                Span::styled(" imports a file", t.muted()),
            ]),
        ];
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(Block::default().padding(Padding::horizontal(1))),
            table_area,
        );
    } else {
        let sel = app.polish_ui.list_sel[kind.index()].min(n - 1);
        let highlight = if focused {
            t.selected().add_modifier(Modifier::BOLD)
        } else {
            t.text().add_modifier(Modifier::BOLD)
        };
        let table = Table::new(rows, widths)
            .header(Row::new(header).style(t.muted().add_modifier(Modifier::BOLD)))
            .column_spacing(2)
            .style(t.text())
            .row_highlight_style(highlight)
            .highlight_symbol(if focused { "› " } else { "  " })
            .highlight_spacing(ratatui::widgets::HighlightSpacing::Always);
        let mut state = TableState::default().with_selected(Some(sel));
        f.render_stateful_widget(table, table_area, &mut state);
        let offset = state.offset();
        for row in 0..table_area.height.saturating_sub(1) {
            let i = offset + row as usize;
            if i >= n {
                break;
            }
            hits.push((
                Rect {
                    y: table_area.y + 1 + row,
                    height: 1,
                    ..table_area
                },
                Hit::ListRow(i),
            ));
        }
    }
    if foot == 0 {
        return;
    }
    let line = Rect {
        y: parts[1].y + 1,
        height: 1,
        ..parts[1]
    };
    f.render_widget(
        Paragraph::new(Span::styled(
            "─".repeat(parts[1].width as usize),
            Style::default().fg(t.border),
        )),
        Rect {
            height: 1,
            ..parts[1]
        },
    );
    let field = match input {
        Some(input) => {
            let mut spans = vec![
                Span::styled(
                    format!("{} ", input.label()),
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled("› ", t.muted()),
            ];
            if let InputFor::Text { say, .. } = &input.what {
                spans.insert(0, Span::styled(format!("\"{say}\" "), t.muted()));
            }
            spans.push(Span::styled(input.text.clone(), t.text()));
            spans.push(Span::styled("▏", Style::default().fg(t.accent)));
            if input.what == InputFor::App {
                if let Some((name, id)) = app.app_suggestion(&input.text, 0) {
                    let typed = input.text.chars().count();
                    let rest: String = name.chars().skip(typed).collect();
                    if name.to_lowercase().starts_with(&input.text.to_lowercase()) {
                        spans.push(Span::styled(rest, t.muted()));
                    }
                    spans.push(Span::styled(format!("  {id}"), t.muted()));
                }
            }
            Line::from(spans)
        }
        None => Line::from(""),
    };
    f.render_widget(Paragraph::new(field), line);
}
