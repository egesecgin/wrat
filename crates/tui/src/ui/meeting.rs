//! The meeting screen.

use super::*;
use crate::app::meeting::Phase;
use wrat_core::segments::{clock, Speaker};

pub(super) fn draw_meeting(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    let m = &app.meeting;
    let time = clock(m.elapsed.as_secs_f64());
    let bold = |c| Style::default().fg(c).add_modifier(Modifier::BOLD);
    let (status, keys): (Line, Keys) = match m.phase {
        Phase::Recording => (
            Line::from(match m.paused {
                true => Span::styled("paused ", bold(t.warn)),
                false => Span::styled("● REC ", bold(t.err)),
            }),
            &[
                ("enter", "finish", KeyHit::None),
                (
                    "p",
                    if m.paused { "go on" } else { "pause" },
                    KeyHit::Code('p'),
                ),
                ("q", "quit, write it up later", KeyHit::Code('q')),
            ],
        ),
        Phase::Writing => (
            Line::from(Span::styled("writing it up ", bold(t.accent))),
            &[("q", "quit, write it up later", KeyHit::Code('q'))],
        ),
        _ => (
            match m.phase {
                Phase::Done => Line::from(Span::styled("✓ written ", bold(t.ok))),
                _ => Line::from(Span::styled("failed ", bold(t.warn))),
            },
            &[
                ("m", "new meeting", KeyHit::Code('m')),
                ("r", "record a take", KeyHit::Code('r')),
                ("o", "open the file", KeyHit::Code('o')),
                ("q", "quit", KeyHit::Code('q')),
            ],
        ),
    };
    let keys: Vec<_> = keys
        .iter()
        .filter(|k| k.0 != "o" || m.phase == Phase::Done)
        .copied()
        .collect();
    let body = chrome(f, app, hits, status, None, Some(&keys));
    let goes = match m.phase {
        Phase::Recording | Phase::Writing => format!(" {} ", m.goes),
        _ => String::new(),
    };
    let block = t
        .block("meeting", true)
        .title(Line::from(Span::styled(goes, t.muted())).right_aligned())
        .padding(ratatui::widgets::Padding::new(2, 2, 1, 1));
    let inner = block.inner(body);
    f.render_widget(block, body);

    if m.phase == Phase::Recording {
        return draw_recording(f, inner, app);
    }
    let mut lines: Vec<Line> = Vec::new();
    let bar = |label: &str, level: f32, color| {
        let room = (inner.width as usize).saturating_sub(9).min(60);
        // Speech is quiet as a share of full scale: the root spreads it out.
        let on = ((level.clamp(0.0, 1.0).sqrt() * room as f32) as usize).min(room);
        Line::from(vec![
            Span::styled(format!("{label:<9}"), t.muted()),
            Span::styled("━".repeat(on), Style::default().fg(color)),
            Span::styled("─".repeat(room - on), t.muted()),
        ])
    };
    if m.phase == Phase::Writing {
        lines.push(Line::from(vec![
            Span::styled(
                if m.summing { "summary" } else { "transcript" },
                t.text().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if m.summing {
                    String::new()
                } else {
                    format!("  {}%", m.percent)
                },
                t.muted(),
            ),
        ]));
        lines.push(Line::default());
        lines.push(bar("", m.percent as f32 * m.percent as f32 / 1e4, t.accent));
    }
    if let Some(done) = &m.done {
        lines.push(Line::from(Span::styled(done.title.clone(), bold(t.fg))));
        lines.push(Line::from(Span::styled(
            format!("{time}, {} words", done.words),
            t.muted(),
        )));
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            done.path.display().to_string(),
            t.text(),
        )));
    }
    let warnings = [
        m.error.clone(),
        m.done.as_ref().and_then(|d| d.warning.clone()),
    ];
    for warning in warnings.into_iter().flatten() {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            warning,
            Style::default().fg(t.warn),
        )));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
}

/// Clock and levels in one line, the words under it, what is wrong at the
/// bottom.
fn draw_recording(f: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme();
    let m = &app.meeting;
    let mut notes: Vec<Line> = [m.problem.clone(), app.engine_missing.clone()]
        .into_iter()
        .flatten()
        .flat_map(|w| {
            wrap_two(
                (&w, Style::default().fg(t.warn)),
                ("", t.text()),
                area.width as usize,
            )
        })
        .collect();
    if m.waiting > 0 {
        notes.push(Line::from(Span::styled(
            format!(
                "{} earlier not written up: wrat meeting --finish",
                m.waiting
            ),
            t.muted(),
        )));
    }
    let foot = if notes.is_empty() {
        0
    } else {
        notes.len() as u16 + 1
    };
    let [head, _, words, _, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(foot.min(1)),
        Constraint::Length(foot.saturating_sub(1)),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(notes), foot);

    let time = clock(m.elapsed.as_secs_f64());
    let mut spans = vec![Span::styled(
        format!("{time:<9}"),
        t.text().add_modifier(Modifier::BOLD),
    )];
    // "you " and "others " and a gap between the two.
    let room = (head.width as usize).saturating_sub(9 + 4 + 3 + 7) / 2;
    let speakers = [
        ("you ", m.levels.0, t.accent),
        ("   others ", m.levels.1, t.ok),
    ];
    for (label, level, color) in speakers {
        // Speech is quiet as a share of full scale: the root spreads it out.
        let room = room.min(32);
        let on = ((level.clamp(0.0, 1.0).sqrt() * room as f32) as usize).min(room);
        spans.push(Span::styled(label, Style::default().fg(color)));
        spans.push(Span::styled("━".repeat(on), Style::default().fg(color)));
        spans.push(Span::styled("─".repeat(room - on), t.muted()));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), head);
    if m.live || !m.lines.is_empty() {
        draw_lines(f, words, app);
    } else {
        draw_past(f, words, app);
    }
}

/// The last lines that fit, the newest at the bottom.
fn draw_lines(f: &mut Frame, area: Rect, app: &App) {
    const LABEL: usize = 8;
    let t = &app.theme();
    let lines = &app.meeting.lines;
    // The time has no room in a narrow window.
    let stamp = if area.width >= 60 { 9 } else { 0 };
    let width = (area.width as usize).saturating_sub(stamp + LABEL);
    let mut rows: Vec<Line> = Vec::new();
    // From the last one up, each from its last row up.
    for (i, line) in lines.iter().enumerate().rev() {
        if rows.len() >= area.height as usize {
            break;
        }
        let first = i == 0 || lines[i - 1].speaker != line.speaker;
        let style = if line.settled { t.text() } else { t.muted() };
        let wrapped = wrap_two((&line.text, style), ("", style), width);
        for (n, words) in wrapped.into_iter().enumerate().rev() {
            let (time, label) = match n {
                0 => (
                    clock(line.at),
                    if first { line.speaker.label() } else { "" },
                ),
                _ => Default::default(),
            };
            let color = match line.speaker {
                Speaker::You => t.accent,
                Speaker::Others => t.ok,
            };
            let mut row = Line::default();
            if stamp > 0 {
                row.push_span(Span::styled(format!("{time:<stamp$}"), t.muted()));
            }
            row.push_span(Span::styled(
                format!("{:<LABEL$}", label.to_lowercase()),
                Style::default().fg(color),
            ));
            row.extend(words);
            rows.push(row);
        }
        if first && i > 0 {
            rows.push(Line::default());
        }
    }
    rows.truncate(area.height as usize);
    rows.reverse();
    let used = rows.len() as u16;
    let area = Rect {
        y: area.y + area.height - used,
        height: used,
        ..area
    };
    f.render_widget(Paragraph::new(rows), area);
}

/// No words to show: the levels of the last while, yours over the others'.
fn draw_past(f: &mut Frame, area: Rect, app: &App) {
    const STEPS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let t = &app.theme();
    let past = &app.meeting.past;
    let height = area.height.saturating_sub(1) / 2;
    let from = past.len().saturating_sub(area.width as usize);
    for (side, color) in [t.accent, t.ok].into_iter().enumerate() {
        let rows: Vec<Line> = (0..height)
            .map(|row| {
                let below = (height - 1 - row) as f32 * 8.0;
                let bars: String = past
                    .iter()
                    .skip(from)
                    .map(|l| {
                        let level = if side == 0 { l.0 } else { l.1 };
                        let tall = level.clamp(0.0, 1.0).sqrt() * height as f32 * 8.0;
                        // A line where it is quiet.
                        let tall = tall.max(1.0);
                        STEPS[(tall - below).clamp(0.0, 8.0) as usize]
                    })
                    .collect();
                Line::from(Span::styled(bars, Style::default().fg(color)))
            })
            .collect();
        let area = Rect {
            y: area.y + side as u16 * (height + 1),
            height,
            ..area
        };
        f.render_widget(Paragraph::new(rows), area);
    }
}
