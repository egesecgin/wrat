//! The meeting screen.

use super::*;
use crate::app::meeting::Phase;
use wrat_core::segments::clock;

pub(super) fn draw_meeting(f: &mut Frame, app: &App, hits: &mut Hits) {
    let t = &app.theme();
    let m = &app.meeting;
    let time = clock(m.elapsed.as_secs_f64());
    let bold = |c| Style::default().fg(c).add_modifier(Modifier::BOLD);
    let (status, keys): (Line, Keys) = match m.phase {
        Phase::Recording => (
            Line::from(vec![
                match m.paused {
                    true => Span::styled("paused ", bold(t.warn)),
                    false => Span::styled("● REC ", bold(t.err)),
                },
                Span::styled(format!("{time} "), t.text()),
            ]),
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
    let block = t
        .block("meeting", true)
        .padding(ratatui::widgets::Padding::new(2, 2, 1, 1));
    let inner = block.inner(body);
    f.render_widget(block, body);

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
    match m.phase {
        Phase::Recording => {
            lines.push(Line::from(Span::styled(time.clone(), bold(t.fg))));
            lines.push(Line::default());
            lines.push(bar("you", m.levels.0, t.accent));
            lines.push(bar("others", m.levels.1, t.ok));
        }
        Phase::Writing => {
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
        _ => {}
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
        m.problem.clone().filter(|_| m.phase == Phase::Recording),
        m.done.as_ref().and_then(|d| d.warning.clone()),
        app.engine_missing
            .clone()
            .filter(|_| m.phase == Phase::Recording),
    ];
    for warning in warnings.into_iter().flatten() {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            warning,
            Style::default().fg(t.warn),
        )));
    }
    if m.waiting > 0 && m.phase == Phase::Recording {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            format!(
                "{} earlier not written up: wrat meeting --finish",
                m.waiting
            ),
            t.muted(),
        )));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
}
