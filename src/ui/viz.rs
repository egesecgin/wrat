//! The visualizer zoo. Everything reads pre-smoothed data from `App`
//! (bands / ridge history / scope buffer) and draws straight into the buffer
//! or a braille Canvas, no allocations beyond per-frame point vectors.
//!
//! Modes:
//!   waterfall, scrolling spectrogram (half-block, double vertical res)
//!   ridge, joy-division pseudo-3D ridgeline of recent spectra
//!   bars, spectrum analyzer with gravity peak caps
//!   rings, polar oscilloscope: waveform orbiting a pulsing core
//!   flame, doom-style fire fed by the spectrum
//!   plasma, analytic sine plasma stirred by loudness
//!   warp, starfield accelerating with your voice
//!   scope, classic triggered oscilloscope

use crate::app::App;
use crate::dsp::trigger_offset;
use crate::ui::theme::{self, Palette};

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::symbols;
use ratatui::widgets::canvas::{Canvas, Context, Line as CLine, Points};
use ratatui::widgets::{Axis, Block, Chart, Dataset, GraphType};
use ratatui::Frame;
use std::cell::{Cell, RefCell};

pub const PARTIALS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
/// Density ramp, empty → solid. Used by the cell-grid visualizers.
const SHADE: [char; 5] = [' ', '░', '▒', '▓', '█'];

// ── bars ────────────────────────────────────────────────────────────────────

pub fn draw_bars(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    let buf = f.buffer_mut();
    let w = area.width as usize;
    let h = area.height as usize;
    if w == 0 || h == 0 || app.bands.is_empty() {
        return;
    }
    let n = app.bands.len();
    for x in 0..w {
        let band = app.bands[(x * n) / w];
        let peak = app.band_peaks[(x * n) / w];
        let height = band * h as f32;
        let peak_row = ((peak * h as f32) as usize).min(h.saturating_sub(1));
        for y in 0..h {
            let row_from_bottom = h - 1 - y;
            let cell_fill = (height - row_from_bottom as f32).clamp(0.0, 1.0);
            let Some(cell) = buf.cell_mut((area.x + x as u16, area.y + y as u16)) else {
                continue;
            };
            if row_from_bottom == peak_row && peak > 0.02 {
                cell.set_char('▔');
                cell.set_fg(pal.hot());
            } else if cell_fill > 0.0 {
                let glyph = PARTIALS[((cell_fill * 7.0) as usize).min(7)];
                cell.set_char(glyph);
                // Color by how high this row sits, gradient climbs the bar.
                cell.set_fg(pal.heat(0.15 + 0.85 * row_from_bottom as f32 / h as f32));
            } else if row_from_bottom == 0 {
                // Idle baseline so silence still shows a living floor.
                cell.set_char('▁');
                cell.set_fg(pal.heat(0.18));
            }
        }
    }
}

// ── ridge (pseudo-3D) ───────────────────────────────────────────────────────

pub fn draw_ridge(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    if area.width < 4 || area.height < 4 {
        return;
    }
    let depth = app.ridge.len();
    let canvas = Canvas::default()
        .marker(symbols::Marker::Braille)
        .x_bounds([0.0, 100.0])
        .y_bounds([0.0, 100.0])
        .paint(|ctx: &mut Context| {
            // Back-to-front: older lines sit higher and dimmer, new line hot.
            // Loudness pushes the whole terrain up, the ridge jumps with
            // your voice instead of politely rippling.
            let boost = 1.0 + app.level as f64 * 2.2;
            for (i, line) in app.ridge.iter().enumerate() {
                let age = (depth - 1 - i) as f64; // 0 = newest
                let base = 8.0 + age * (80.0 / depth.max(1) as f64);
                let amp = 46.0 * boost * (1.0 - age / (depth as f64 * 1.6));
                let freshness = 1.0 - age as f32 / depth.max(1) as f32;
                let color = pal.heat((freshness * (0.75 + app.level * 0.5)).min(1.0));
                // Perspective pinch: older rows are slightly narrower.
                let inset = age * (14.0 / depth.max(1) as f64);
                let n = line.len();
                let mut prev: Option<(f64, f64)> = None;
                for (j, v) in line.iter().enumerate() {
                    let x = inset + (100.0 - 2.0 * inset) * j as f64 / (n - 1).max(1) as f64;
                    let y = base + *v as f64 * amp;
                    if let Some((px, py)) = prev {
                        ctx.draw(&CLine {
                            x1: px,
                            y1: py,
                            x2: x,
                            y2: y,
                            color,
                        });
                    }
                    prev = Some((x, y));
                }
            }
        });
    f.render_widget(canvas, area);
}

// ── rings (polar scope) ─────────────────────────────────────────────────────

pub fn draw_rings(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    if area.width < 8 || area.height < 4 {
        return;
    }
    // Terminal cells are ~2:1, widen x bounds so circles look round.
    let aspect = 2.0;
    let level = app.level as f64;
    // The disc spins (faster when loud) and wobbles its tilt like a coin
    // settling on a table, flat 2D primitives, honest 3D feel.
    let t = crate::ui::anim_t() as f64;
    let spin = t * (0.6 + level * 5.0);
    let tilt = 0.62 + 0.3 * (t * 0.55).sin();
    let canvas = Canvas::default()
        .marker(symbols::Marker::Braille)
        .x_bounds([-50.0 * aspect, 50.0 * aspect])
        .y_bounds([-50.0, 50.0])
        .paint(move |ctx: &mut Context| {
            // Ghost rings: older snapshots lag behind in the spin, a trail
            // of the disc's recent past.
            for (gi, snap) in app.ring_ghosts.iter().enumerate() {
                let lag = (app.ring_ghosts.len() - gi) as f64;
                let fade = 0.22 + 0.16 * gi as f32;
                paint_ring(
                    ctx,
                    snap,
                    24.0 - 3.0 * lag + level * 10.0,
                    12.0 + level * 14.0,
                    pal,
                    fade,
                    spin - lag * 0.35,
                    tilt,
                );
            }
            // Live ring: radius and waveform amplitude both breathe with the
            // level, so speech visibly swells the whole figure.
            paint_ring(
                ctx,
                &app.scope_buf,
                26.0 + level * 14.0,
                14.0 + level * 22.0,
                pal,
                0.95,
                spin,
                tilt,
            );
            // Pulsing core.
            let core = 3.0 + level * 16.0;
            let mut pts = Vec::with_capacity(64);
            for k in 0..48 {
                let a = k as f64 / 48.0 * std::f64::consts::TAU;
                pts.push((a.cos() * core * aspect, a.sin() * core * tilt));
            }
            ctx.draw(&Points {
                coords: &pts,
                color: pal.heat(0.55 + app.level * 0.4),
            });
        });
    f.render_widget(canvas, area);
}

#[allow(clippy::too_many_arguments)]
fn paint_ring(
    ctx: &mut Context,
    samples: &[f32],
    radius: f64,
    amp: f64,
    pal: &Palette,
    brightness: f32,
    phase: f64,
    tilt: f64,
) {
    if samples.len() < 32 {
        return;
    }
    let aspect = 2.0;
    let take = samples.len().min(1024);
    let slice = &samples[samples.len() - take..];
    let mut prev: Option<(f64, f64)> = None;
    for (i, &s) in slice.iter().enumerate() {
        let frac = i as f64 / take as f64;
        let angle = frac * std::f64::consts::TAU + phase;
        let r = radius + s as f64 * amp;
        // tilt squashes Y, the ring reads as a disc seen at an angle, and
        // the near edge (sin > 0) renders hotter than the far edge
        let (x, y) = (angle.cos() * r * aspect, angle.sin() * r * tilt);
        let near = (angle.sin() * 0.5 + 0.5) as f32;
        let color = pal.heat((brightness * (0.55 + near * 0.55)).min(1.0));
        if let Some((px, py)) = prev {
            ctx.draw(&CLine {
                x1: px,
                y1: py,
                x2: x,
                y2: y,
                color,
            });
        }
        prev = Some((x, y));
    }
}

// ── duo (double-trace scope) ────────────────────────────────────────────────

/// Two waveform traces braiding around a dotted center axis. The traces are
/// pre-smoothed in screen space (App::duo_a / duo_b, EMA over frames) and
/// drawn as connected line segments, steady curves instead of dancing dots.
pub fn draw_duo(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    if area.width < 8 || area.height < 4 {
        return;
    }
    let n = app.duo_a.len();
    let bound = {
        let peak = app
            .duo_a
            .iter()
            .chain(app.duo_b.iter())
            .fold(0.0f32, |m, v| m.max(v.abs()));
        peak.clamp(0.08, 1.0) as f64 * 1.25
    };
    let axis: Vec<(f64, f64)> = (0..area.width as usize)
        .step_by(2)
        .map(|c| (c as f64 * n as f64 / area.width as f64, 0.0))
        .collect();
    let canvas = Canvas::default()
        .marker(symbols::Marker::Braille)
        .x_bounds([0.0, (n - 1) as f64])
        .y_bounds([-bound, bound])
        .paint(move |ctx: &mut Context| {
            ctx.draw(&Points {
                coords: &axis,
                color: theme::PANEL,
            });
            for (trace, tone) in [(&app.duo_b, 0.5f32), (&app.duo_a, 0.9f32)] {
                let color = pal.heat(tone);
                for i in 1..n {
                    ctx.draw(&CLine {
                        x1: (i - 1) as f64,
                        y1: trace[i - 1] as f64,
                        x2: i as f64,
                        y2: trace[i] as f64,
                        color,
                    });
                }
            }
        });
    f.render_widget(canvas, area);
}

// ── lissa (rotating lissajous / vectorscope homage) ─────────────────────────

/// X = the signal, Y = the signal a fixed delay later, the scope-tui
/// vectorscope idea for a mono mic. The whole figure slowly rotates and its
/// size follows loudness, giving it a spun-in-space feel.
pub fn draw_lissa(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    if area.width < 8 || area.height < 4 {
        return;
    }
    let n = app.duo_a.len();
    let rot = crate::ui::anim_t() * (0.35 + app.level * 2.0);
    let (sr, cr) = (rot.sin() as f64, rot.cos() as f64);
    let gain = {
        let peak = app.duo_a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        1.0 / peak.clamp(0.1, 1.0) as f64
    };
    let scale = 0.75 + app.level as f64 * 0.5;
    let aspect = 2.0;
    let canvas = Canvas::default()
        .marker(symbols::Marker::Braille)
        .x_bounds([-1.6 * aspect, 1.6 * aspect])
        .y_bounds([-1.6, 1.6])
        .paint(move |ctx: &mut Context| {
            let delay = n / 3;
            let mut prev: Option<(f64, f64)> = None;
            for i in 0..n {
                let x0 = app.duo_a[i] as f64 * gain * scale;
                let y0 = app.duo_a[(i + delay) % n] as f64 * gain * scale;
                // rotate the plane
                let x = (x0 * cr - y0 * sr) * aspect;
                let y = x0 * sr + y0 * cr;
                if let Some((px, py)) = prev {
                    ctx.draw(&CLine {
                        x1: px,
                        y1: py,
                        x2: x,
                        y2: y,
                        color: pal.heat(0.35 + (i as f32 / n as f32) * 0.6),
                    });
                }
                prev = Some((x, y));
            }
        });
    f.render_widget(canvas, area);
}

// ── matrix (band-driven glyph rain) ─────────────────────────────────────────

const RAIN_GLYPHS: [char; 16] = [
    '0', '1', '7', 'x', 'z', 'k', 'w', 'r', 'a', 't', '·', '˙', '+', '¦', '‡', '¬',
];

/// Digital rain whose speed and glow follow the spectrum: drops in busy
/// frequency bands fall faster and burn brighter.
pub fn draw_matrix(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    let buf = f.buffer_mut();
    let w = area.width as usize;
    let h = area.height as usize;
    if w == 0 || h == 0 || app.rain.is_empty() {
        return;
    }
    let tick = crate::ui::anim_t();
    for x in 0..w {
        let (pos, _) = app.rain[x * app.rain.len() / w];
        let head = pos * h as f32;
        let band = app.bands[x * app.bands.len() / w];
        let tail = 4 + (band * 10.0) as i32;
        for d in 0..tail {
            let y = head as i32 - d;
            if y < 0 || y >= h as i32 {
                continue;
            }
            let Some(cell) = buf.cell_mut((area.x + x as u16, area.y + y as u16)) else {
                continue;
            };
            // glyphs churn faster in loud columns
            let churn = (tick * (2.0 + band * 18.0)) as u32;
            let pick = (cell_noise(x as u16, y as u16, churn) * RAIN_GLYPHS.len() as f32) as usize;
            cell.set_char(RAIN_GLYPHS[pick.min(RAIN_GLYPHS.len() - 1)]);
            let fade = 1.0 - d as f32 / tail as f32;
            cell.set_fg(if d == 0 {
                pal.heat(0.95)
            } else {
                pal.heat((0.15 + fade * 0.6 + band * 0.25).min(1.0))
            });
        }
    }
}

// ── swarm (loudness-kicked particle cloud) ──────────────────────────────────

/// A cloud of particles orbiting the center; every burst of voice kicks them
/// outward and they swirl back home. Braille-rendered with size-by-velocity.
pub fn draw_swarm(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    if area.width < 8 || area.height < 4 || app.swarm.is_empty() {
        return;
    }
    let aspect = 2.0;
    let canvas = Canvas::default()
        .marker(symbols::Marker::Braille)
        .x_bounds([0.0, aspect])
        .y_bounds([0.0, 1.0])
        .paint(move |ctx: &mut Context| {
            // faint center pulse ring
            let r = 0.03 + app.level as f64 * 0.12;
            let mut ring = Vec::with_capacity(24);
            for k in 0..24 {
                let a = k as f64 / 24.0 * std::f64::consts::TAU;
                ring.push((aspect * 0.5 + a.cos() * r * aspect, 0.5 + a.sin() * r));
            }
            ctx.draw(&Points {
                coords: &ring,
                color: pal.heat(0.3 + app.level * 0.3),
            });
            for p in app.swarm.iter() {
                let speed = (p.2 * p.2 + p.3 * p.3).sqrt();
                let heat = (0.35 + p.4 * 0.25 + speed * 28.0).min(1.0);
                let pt = [(p.0 as f64 * aspect, 1.0 - p.1 as f64)];
                ctx.draw(&Points {
                    coords: &pt,
                    color: pal.heat(heat),
                });
                // short motion streak for fast particles
                if speed > 0.004 {
                    ctx.draw(&CLine {
                        x1: pt[0].0,
                        y1: pt[0].1,
                        x2: (p.0 - p.2 * 3.0) as f64 * aspect,
                        y2: 1.0 - (p.1 - p.3 * 3.0) as f64,
                        color: pal.heat(heat * 0.6),
                    });
                }
            }
        });
    f.render_widget(canvas, area);
}

// ── flame (doom fire fed by the spectrum) ───────────────────────────────────

thread_local! {
    /// (cols, rows, heat). Rows are twice the cell height, each cell draws two
    /// vertical pixels with a half block. Lives here rather than in `App`
    /// because it only ever needs the draw area, which `App` doesn't know.
    static FIRE: RefCell<(usize, usize, Vec<f32>)> = const { RefCell::new((0, 0, Vec::new())) };
}

/// The classic Doom fire: the bottom row is seeded with band energy, heat
/// creeps upward with a random sideways stagger and cools as it goes, so loud
/// frequencies throw tall tongues of flame where their bars would be.
pub fn draw_flame(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    let (w, h) = (area.width as usize, area.height as usize);
    if w == 0 || h == 0 || app.bands.is_empty() {
        return;
    }
    let salt = (crate::ui::anim_t() * 60.0) as u32;
    FIRE.with(|state| {
        let mut state = state.borrow_mut();
        if state.0 != w || state.1 != h * 2 {
            *state = (w, h * 2, vec![0.0; w * h * 2]);
        }
        let (gw, gh) = (state.0, state.1);
        let grid = &mut state.2;

        // Seed the hearth from the spectrum, with a floor so it never dies.
        let nb = app.bands.len();
        for x in 0..gw {
            let band = app.bands[x * nb / gw];
            grid[(gh - 1) * gw + x] = (0.34 + band * 1.7 + app.level * 0.5).min(1.7);
        }
        // Louder voice = slower cooling = taller flames. Scaled by grid height
        // so a tall window doesn't just get a taller fire, it gets the same
        // fire at more resolution.
        let cool = (0.045 * 40.0 / gh as f32) / (1.0 + app.level * 2.5);
        for y in 1..gh {
            for x in 0..gw {
                let src = grid[y * gw + x];
                let r = cell_noise(x as u16, y as u16, salt);
                let dx = (r * 3.0) as i32 - 1;
                let nx = (x as i32 + dx).clamp(0, gw as i32 - 1) as usize;
                grid[(y - 1) * gw + nx] = (src - cool * (0.35 + r)).max(0.0);
            }
        }

        let buf = f.buffer_mut();
        for y in 0..h {
            for x in 0..w {
                let up = grid[(y * 2) * gw + x].min(1.0);
                let lo = grid[(y * 2 + 1) * gw + x].min(1.0);
                let Some(cell) = buf.cell_mut((area.x + x as u16, area.y + y as u16)) else {
                    continue;
                };
                cell.set_char('▀');
                cell.set_fg(pal.heat(up));
                cell.set_bg(pal.heat(lo));
            }
        }
    });
}

// ── plasma (analytic sine field) ────────────────────────────────────────────

/// Demoscene plasma: four interfering sine fields, one of them radial. The
/// stirring speed follows loudness and each column's brightness is pushed by
/// its own frequency band, so the field ripples in time with what you say.
pub fn draw_plasma(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    let (cols, rows) = (area.width as usize, area.height as usize);
    if cols == 0 || rows == 0 || app.bands.is_empty() {
        return;
    }
    let swirl = crate::ui::anim_t() * (0.4 + app.level * 2.2);
    let nb = app.bands.len();
    let buf = f.buffer_mut();
    for y in 0..rows {
        for x in 0..cols {
            let fx = x as f32 / cols as f32;
            let fy = y as f32 / rows as f32;
            let (dx, dy) = (fx - 0.5, (fy - 0.5) * 0.5);
            let d = (dx * dx + dy * dy).sqrt();
            let v = (fx * 9.0 + swirl).sin()
                + (fy * 7.0 - swirl * 0.8).sin()
                + ((fx + fy) * 6.0 + swirl * 1.4).sin()
                + (d * 22.0 - swirl * 2.6).sin();
            let n = (v * 0.125 + 0.5).clamp(0.0, 1.0);
            let band = app.bands[x * nb / cols];
            let heat = (n * (0.5 + band * 1.2 + app.level * 0.4)).clamp(0.0, 1.0);
            let Some(cell) = buf.cell_mut((area.x + x as u16, area.y + y as u16)) else {
                continue;
            };
            cell.set_char(SHADE[((heat * 4.99) as usize).min(4)]);
            cell.set_fg(pal.heat(0.2 + heat * 0.8));
        }
    }
}

// ── warp (starfield) ────────────────────────────────────────────────────────

thread_local! {
    /// Distance flown so far; loudness is throttle.
    static WARP: Cell<f32> = const { Cell::new(0.0) };
}

const STARS: u32 = 260;

/// Flying into a starfield. Stars stream out of the middle, accelerating as
/// they near the viewer, and every loud moment shoves the throttle forward so
/// speech reads as a jump to lightspeed.
pub fn draw_warp(f: &mut Frame, area: Rect, app: &App) {
    let pal = app.palette();
    if area.width < 8 || area.height < 4 {
        return;
    }
    let level = app.level;
    // Keep the accumulator small; only its fractional part matters per star.
    let flown = WARP.with(|c| {
        let v = (c.get() + 0.004 + level * 0.06) % 1024.0;
        c.set(v);
        v
    });
    let aspect = 2.0;
    let canvas = Canvas::default()
        .marker(symbols::Marker::Braille)
        .x_bounds([-aspect, aspect])
        .y_bounds([-1.0, 1.0])
        .paint(move |ctx: &mut Context| {
            for k in 0..STARS {
                let key = k as u16;
                let ang = cell_noise(key, 1, 1) * std::f32::consts::TAU;
                let speed = 0.5 + cell_noise(key, 2, 1);
                // Each star's own phase, wrapped: 0 = far away, 1 = past you.
                let d = (cell_noise(key, 3, 1) + flown * speed).fract();
                let r = d * d * 1.55;
                if r > 1.9 {
                    continue;
                }
                // Streak length grows with speed, that's the warp look.
                let back = (d - 0.02 - level * 0.09).max(0.0);
                let r0 = back * back * 1.55;
                let (c, s) = (ang.cos() as f64, ang.sin() as f64);
                let color = pal.heat(0.15 + d * 0.85);
                ctx.draw(&CLine {
                    x1: c * r0 as f64 * aspect,
                    y1: s * r0 as f64,
                    x2: c * r as f64 * aspect,
                    y2: s * r as f64,
                    color,
                });
            }
            // Core glow you are flying into.
            let core = 0.02 + level as f64 * 0.09;
            let mut pts = Vec::with_capacity(24);
            for k in 0..24 {
                let a = k as f64 / 24.0 * std::f64::consts::TAU;
                pts.push((a.cos() * core * aspect, a.sin() * core));
            }
            ctx.draw(&Points {
                coords: &pts,
                color: pal.heat(0.55 + level * 0.4),
            });
        });
    f.render_widget(canvas, area);
}

// ── finish animations (transcription done) ──────────────────────────────────

/// How long the done animation runs. Shared by the app clock and the drawing.
pub const FINISH_MS: u64 = 900;

/// The done-animation roster. Config picks one by name, or "random" (the
/// default) rolls a fresh one, with a fresh seed, on every copy: the seed
/// decides symmetry, spin, ring counts and the color pairing, so the same
/// effect never plays back the same way twice.
#[derive(Clone, Copy, PartialEq)]
pub enum FinishFx {
    Rings,
    Kaleido,
    Bloom,
    Ripple,
    Spiral,
}

impl FinishFx {
    pub const ALL: [FinishFx; 5] = [
        FinishFx::Rings,
        FinishFx::Kaleido,
        FinishFx::Bloom,
        FinishFx::Ripple,
        FinishFx::Spiral,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FinishFx::Rings => "rings",
            FinishFx::Kaleido => "kaleido",
            FinishFx::Bloom => "bloom",
            FinishFx::Ripple => "ripple",
            FinishFx::Spiral => "spiral",
        }
    }

    /// `None` for "random" (and for anything unrecognized).
    pub fn from_name(name: &str) -> Option<FinishFx> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    pub fn random(seed: u32) -> FinishFx {
        Self::ALL[seed as usize % Self::ALL.len()]
    }
}

/// Settings choices: "random" plus every effect by name.
pub fn finish_choices() -> Vec<String> {
    std::iter::once("random".to_string())
        .chain(FinishFx::ALL.iter().map(|f| f.name().to_string()))
        .collect()
}

/// Finish animations get their own color story instead of the current theme:
/// the seed picks two palettes and the art blends between them, so back-to-back
/// copies look nothing alike.
fn duo_pal(seed: u32) -> (&'static Palette, &'static Palette) {
    let n = theme::PALETTES.len() as u32;
    (
        &theme::PALETTES[(seed % n) as usize],
        &theme::PALETTES[((seed / 11 + 1) % n) as usize],
    )
}

/// Per-cell polar coordinates around the middle. Radius is normalized to the
/// half-height and x is de-squashed for 2:1 cells, so circles are circles.
fn polar(x: u16, y: u16, area: Rect) -> (f32, f32) {
    let cx = area.width as f32 / 2.0;
    let cy = area.height as f32 / 2.0;
    let dx = ((x - area.x) as f32 - cx) / 2.0;
    let dy = (y - area.y) as f32 - cy;
    ((dx * dx + dy * dy).sqrt() / cy.max(1.0), dy.atan2(dx))
}

/// Draw `ch` when the art is bright enough, otherwise erase the record screen
/// underneath once the animation's front has swept past this cell.
fn paint_or_clear(
    cell: &mut ratatui::buffer::Cell,
    inten: f32,
    front: f32,
    r: f32,
    ch: char,
    color: ratatui::style::Color,
) {
    if inten > 0.14 {
        cell.set_char(ch);
        cell.set_fg(color);
        cell.set_bg(ratatui::style::Color::Reset);
    } else if r < front {
        blank(cell);
    }
}

pub fn draw_finish(f: &mut Frame, area: Rect, pal: &Palette, progress: f32, fx: FinishFx, seed: u32) {
    match fx {
        FinishFx::Rings => finish_rings(f, area, progress, seed),
        FinishFx::Kaleido => finish_kaleido(f, area, progress, seed),
        FinishFx::Bloom => finish_bloom(f, area, progress, seed),
        FinishFx::Ripple => finish_ripple(f, area, progress, seed),
        FinishFx::Spiral => finish_spiral(f, area, progress, seed),
    }
    draw_check(f, area, pal, progress);
}

/// The check lands in the middle once the effect has cleared the centre. Same
/// mark every time on purpose: it's the "copied" signal, not decoration.
fn draw_check(f: &mut Frame, area: Rect, pal: &Palette, progress: f32) {
    if progress <= 0.35 {
        return;
    }
    let buf = f.buffer_mut();
    let cx = area.width / 2;
    let cy = area.height / 2;
    let fade = ((progress - 0.35) / 0.3).clamp(0.0, 1.0);
    for (row, art) in ["  ▗", " ▝▚", "▝▘ "].iter().enumerate() {
        for (col, ch) in art.chars().enumerate() {
            if ch == ' ' {
                continue;
            }
            let x = area.x + cx.saturating_sub(1) + col as u16;
            let y = area.y + cy.saturating_sub(1) + row as u16;
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_char(ch);
                cell.set_fg(pal.heat(0.5 + fade * 0.5));
                cell.set_bg(ratatui::style::Color::Reset);
            }
        }
    }
}

/// Concentric rings bloom outward from the middle while the old frame wipes.
fn finish_rings(f: &mut Frame, area: Rect, progress: f32, seed: u32) {
    let (pa, pb) = duo_pal(seed);
    let count = 2 + (seed >> 3) % 3; // 2..4 rings chasing each other
    let buf = f.buffer_mut();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let (r, a) = polar(x, y, area);
            let Some(cell) = buf.cell_mut((x, y)) else { continue };
            if r < progress * 1.35 {
                blank(cell);
            }
            for i in 0..count {
                let speed = 1.0 - i as f32 * 0.22;
                let front = (progress * speed * 1.3 - i as f32 * 0.1).clamp(0.0, 2.0);
                if (r - front).abs() < 0.06 && front > 0.0 && front < 1.2 {
                    let t = 0.95 - i as f32 * 0.18;
                    cell.set_char(if i == 0 { '◦' } else { '·' });
                    cell.set_fg(crate::ui::mix(pa.heat(t), pb.heat(t), (a.sin() * 0.5 + 0.5).abs()));
                    cell.set_bg(ratatui::style::Color::Reset);
                }
            }
        }
    }
}

/// Mirrored wedges rotating around the middle: the seed sets the fold count,
/// the spin direction and speed, how many radial waves ride outward, and how
/// the two palettes are mixed. Every play is a different mandala.
fn finish_kaleido(f: &mut Frame, area: Rect, progress: f32, seed: u32) {
    let (pa, pb) = duo_pal(seed);
    let folds = (3 + seed % 7) as f32; // 3..9 mirrored wedges
    let dir = if seed & 1 == 0 { 1.0 } else { -1.0 };
    let spin = dir * (0.9 + ((seed >> 3) % 5) as f32 * 0.6);
    let waves = 4.0 + ((seed >> 6) % 9) as f32;
    let bias = cell_noise(seed as u16, 5, seed);
    let wedge = std::f32::consts::TAU / folds;
    let front = progress * 1.6;
    let buf = f.buffer_mut();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let (r, a) = polar(x, y, area);
            // Fold the angle into one wedge, then mirror it: kaleidoscope.
            let mut af = (a + spin * progress * 2.0).rem_euclid(wedge) / wedge;
            if af > 0.5 {
                af = 1.0 - af;
            }
            let ripple = (r * waves * 3.0 - progress * 10.0).sin() * 0.5 + 0.5;
            let petal = (af * std::f32::consts::TAU).cos() * 0.5 + 0.5;
            // Expanding envelope so the mandala grows out of the centre.
            let env = ((front - r) * 2.2).clamp(0.0, 1.0);
            let inten = (ripple * 0.55 + petal * 0.65) * env * (1.0 - progress * 0.3);
            let Some(cell) = buf.cell_mut((x, y)) else { continue };
            let color = crate::ui::mix(pa.heat(inten.min(1.0)), pb.heat(petal), bias * 0.6 + af * 0.6);
            let ch = SHADE[((inten * 4.6) as usize).min(4)];
            paint_or_clear(cell, inten, front, r, ch, color);
        }
    }
}

/// A rose curve opens its petals from the middle and fades.
fn finish_bloom(f: &mut Frame, area: Rect, progress: f32, seed: u32) {
    let (pa, pb) = duo_pal(seed);
    let petals = (3 + seed % 6) as f32;
    let twist = ((seed >> 4) % 5) as f32 * 0.4;
    let grow = progress.powf(0.65) * 1.25;
    let front = progress * 1.5;
    let buf = f.buffer_mut();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let (r, a) = polar(x, y, area);
            let edge = grow * (0.55 + 0.45 * (a * petals + twist * progress * 6.0).cos());
            let d = (r - edge).abs();
            // Bright rim (a cell tall, or it breaks into dots), filled body.
            let inten = if d < 0.09 {
                1.0 - progress * 0.3
            } else if r < edge {
                (1.0 - (r / edge.max(0.001)).powi(2) * 0.45) * (1.0 - progress * 0.45)
            } else {
                0.0
            };
            let Some(cell) = buf.cell_mut((x, y)) else { continue };
            let color = crate::ui::mix(pa.heat(inten.min(1.0)), pb.heat(0.75), (a * petals).sin().abs());
            let ch = if d < 0.09 { '●' } else { SHADE[((inten * 4.6) as usize).min(4)] };
            paint_or_clear(cell, inten, front, r, ch, color);
        }
    }
}

/// Two or three seeded drops interfere, crests race outward.
fn finish_ripple(f: &mut Frame, area: Rect, progress: f32, seed: u32) {
    let (pa, pb) = duo_pal(seed);
    let drops = 2 + seed % 3;
    let k = 12.0 + ((seed >> 5) % 8) as f32;
    let front = progress * 1.7;
    // Drop centres in normalized (r, angle) around the middle.
    let src: Vec<(f32, f32)> = (0..drops)
        .map(|i| {
            let a = cell_noise(i as u16, 61, seed) * std::f32::consts::TAU;
            let d = 0.15 + cell_noise(i as u16, 67, seed) * 0.5;
            (a.cos() * d, a.sin() * d)
        })
        .collect();
    let buf = f.buffer_mut();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let (r, a) = polar(x, y, area);
            let (px, py) = (a.cos() * r, a.sin() * r);
            let mut h = 0.0;
            for (sx, sy) in &src {
                let dd = ((px - sx).powi(2) + (py - sy).powi(2)).sqrt();
                h += (dd * k - progress * 14.0).sin() / (1.0 + dd * 1.5);
            }
            // Gain: the raw interference sum peaks well under 1, and a crest
            // that only reaches the first shade level reads as static.
            let crest = (h / drops as f32 * 2.6).abs().min(1.0);
            let inten = crest * ((front - r) * 2.0).clamp(0.0, 1.0) * (1.0 - progress * 0.35);
            let Some(cell) = buf.cell_mut((x, y)) else { continue };
            let color = crate::ui::mix(pa.heat(inten.min(1.0)), pb.heat(crest.min(1.0)), 0.45);
            let ch = SHADE[((inten * 4.6) as usize).min(4)];
            paint_or_clear(cell, inten, front, r, ch, color);
        }
    }
}

/// Spiral arms sweep out of the middle like a pinwheel.
fn finish_spiral(f: &mut Frame, area: Rect, progress: f32, seed: u32) {
    let (pa, pb) = duo_pal(seed);
    let arms = (2 + seed % 4) as f32;
    let dir = if (seed >> 2) & 1 == 0 { 1.0 } else { -1.0 };
    let twist = 3.0 + ((seed >> 7) % 6) as f32;
    let front = progress * 1.6;
    let wedge = std::f32::consts::TAU / arms;
    let buf = f.buffer_mut();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let (r, a) = polar(x, y, area);
            // Distance to the nearest arm, in angle.
            let theta = a + r * twist * dir - progress * std::f32::consts::TAU * dir;
            let off = (theta.rem_euclid(wedge) / wedge - 0.5).abs() * 2.0; // 0 = on arm
            let width = 0.35 + r * 0.25;
            let inten = ((1.0 - off / width).max(0.0))
                * ((front - r) * 2.4).clamp(0.0, 1.0)
                * (1.0 - progress * 0.25);
            let Some(cell) = buf.cell_mut((x, y)) else { continue };
            let color = crate::ui::mix(pa.heat(inten.min(1.0)), pb.heat(1.0 - r.min(1.0)), 0.5);
            let ch = SHADE[((inten * 4.6) as usize).min(4)];
            paint_or_clear(cell, inten, front, r, ch, color);
        }
    }
}

// ── sparkle dissolve (exit animation) ───────────────────────────────────────

const SPARKS: [char; 6] = ['✦', '✧', '˖', '·', '+', '*'];

/// Cheap deterministic per-cell noise, no rng state, twinkles over time.
pub fn cell_noise(x: u16, y: u16, salt: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374_761_393)
        ^ (y as u32).wrapping_mul(668_265_263)
        ^ salt.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h >> 8) & 0xffff) as f32 / 65_535.0
}

/// The exit-animation roster, one is picked at random every time the window
/// closes, so no two goodbyes look the same.
#[derive(Clone, Copy)]
pub enum ExitFx {
    Sparkle,
    Fireworks,
    Melt,
    Implode,
    Wipe,
}

impl ExitFx {
    pub fn random(seed: u32) -> ExitFx {
        match seed % 5 {
            0 => ExitFx::Sparkle,
            1 => ExitFx::Fireworks,
            2 => ExitFx::Melt,
            3 => ExitFx::Implode,
            _ => ExitFx::Wipe,
        }
    }
}

pub fn draw_exit(f: &mut Frame, area: Rect, pal: &Palette, progress: f32, fx: ExitFx, seed: u32) {
    match fx {
        ExitFx::Sparkle => draw_sparkles(f, area, pal, progress),
        ExitFx::Fireworks => draw_fireworks(f, area, pal, progress, seed),
        ExitFx::Melt => draw_melt(f, area, pal, progress, seed),
        ExitFx::Implode => draw_implode(f, area, pal, progress),
        ExitFx::Wipe => draw_wipe(f, area, pal, progress),
    }
}

/// Dissolve whatever is on screen into drifting sparks. `progress` 0→1:
/// cells wink out in random order, each briefly flaring as a spark.
pub fn draw_sparkles(f: &mut Frame, area: Rect, pal: &Palette, progress: f32) {
    let buf = f.buffer_mut();
    let twinkle_salt = (progress * 10.0) as u32; // reshuffle sparks ~10x/anim
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let gone_at = cell_noise(x, y, 7);
            if progress >= gone_at {
                let Some(cell) = buf.cell_mut((x, y)) else { continue };
                let since = progress - gone_at;
                if since < 0.12 {
                    // flare: bright spark right as the cell dies
                    let pick = (cell_noise(x, y, 11 + twinkle_salt) * SPARKS.len() as f32)
                        as usize;
                    cell.set_char(SPARKS[pick.min(SPARKS.len() - 1)]);
                    cell.set_fg(pal.heat(0.75 + cell_noise(x, y, 3) * 0.25));
                    cell.set_bg(ratatui::style::Color::Reset);
                } else {
                    cell.set_char(' ');
                    cell.set_fg(ratatui::style::Color::Reset);
                    cell.set_bg(ratatui::style::Color::Reset);
                }
            }
        }
    }
}

fn blank(cell: &mut ratatui::buffer::Cell) {
    cell.set_char(' ');
    cell.set_fg(ratatui::style::Color::Reset);
    cell.set_bg(ratatui::style::Color::Reset);
}

/// Rockets climb, burst into radial sparks with a little gravity droop,
/// while the screen underneath fades out.
fn draw_fireworks(f: &mut Frame, area: Rect, pal: &Palette, progress: f32, seed: u32) {
    let buf = f.buffer_mut();
    // fade the old screen: cells die front-loaded so the bursts own the stage
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            if progress * 1.6 >= cell_noise(x, y, 31) {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    blank(cell);
                }
            }
        }
    }
    let w = area.width as f32;
    let h = area.height as f32;
    let rockets = 4u32;
    for r in 0..rockets {
        let rx = cell_noise(r as u16, 3, seed) * 0.8 + 0.1; // launch column 10..90%
        let apex_y = cell_noise(r as u16, 5, seed) * 0.3 + 0.15; // burst height
        let stagger = cell_noise(r as u16, 9, seed) * 0.25; // launch delay
        let t = ((progress - stagger) / (1.0 - stagger)).clamp(0.0, 1.0);
        let burst_at = 0.35;
        let hue = cell_noise(r as u16, 13, seed);
        if t <= 0.0 {
            continue;
        }
        let cx = rx * w;
        if t < burst_at {
            // ascent: bright head + fading tail
            let ft = t / burst_at;
            let head_y = h - 1.0 - ft * (h * (1.0 - apex_y) - 1.0);
            for tail in 0..4 {
                let yy = head_y + tail as f32 * 1.2;
                if yy >= h {
                    continue;
                }
                if let Some(cell) = buf.cell_mut((area.x + cx as u16, area.y + yy as u16)) {
                    cell.set_char(if tail == 0 { '⁂' } else { '˙' });
                    cell.set_fg(pal.heat(0.9 - tail as f32 * 0.2));
                }
            }
        } else {
            // burst: radial sparks, slowing down, drooping, fading
            let bt = (t - burst_at) / (1.0 - burst_at);
            let apex = (cx, apex_y * h);
            let sparks = 18u32;
            for k in 0..sparks {
                let ang = k as f32 / sparks as f32 * std::f32::consts::TAU
                    + cell_noise(k as u16, r as u16, seed + 17);
                let speed = 0.6 + cell_noise(k as u16, 19, seed + r) * 0.6;
                let dist = bt.sqrt() * speed * h * 0.9;
                let px = apex.0 + ang.cos() * dist * 2.0; // aspect
                let py = apex.1 + ang.sin() * dist + bt * bt * h * 0.35; // gravity
                if px < 0.0 || py < 0.0 || px >= w || py >= h {
                    continue;
                }
                if bt + cell_noise(k as u16, 23, seed) * 0.3 > 1.0 {
                    continue; // spark burned out
                }
                if let Some(cell) = buf.cell_mut((area.x + px as u16, area.y + py as u16)) {
                    let pick = (cell_noise(k as u16, 29, seed) * SPARKS.len() as f32) as usize;
                    cell.set_char(SPARKS[pick.min(SPARKS.len() - 1)]);
                    cell.set_fg(pal.heat((hue * 0.5 + 0.5 - bt * 0.35).clamp(0.1, 1.0)));
                }
            }
        }
    }
}

/// Columns of the old screen slide off the bottom at different speeds,
/// with a hot "drip" at each column's trailing edge.
fn draw_melt(f: &mut Frame, area: Rect, pal: &Palette, progress: f32, seed: u32) {
    let buf = f.buffer_mut();
    let h = area.height as i32;
    // snapshot the current frame so we can shift it
    let mut snap: Vec<Vec<(String, ratatui::style::Color, ratatui::style::Color)>> = Vec::new();
    for y in area.y..area.y + area.height {
        let mut row = Vec::new();
        for x in area.x..area.x + area.width {
            let cell = &buf[(x, y)];
            row.push((cell.symbol().to_string(), cell.fg, cell.bg));
        }
        snap.push(row);
    }
    for (xi, x) in (area.x..area.x + area.width).enumerate() {
        let speed = 0.6 + cell_noise(x, 41, seed) * 1.2;
        let offset = (progress * speed * h as f32 * 1.4) as i32;
        for (yi, y) in (area.y..area.y + area.height).enumerate() {
            let Some(cell) = buf.cell_mut((x, y)) else { continue };
            let src = yi as i32 - offset;
            if src >= 0 {
                let (sym, fg, bg) = &snap[src as usize][xi];
                cell.set_symbol(sym);
                cell.set_fg(*fg);
                cell.set_bg(*bg);
            } else if src == -1 {
                cell.set_char('▄');
                cell.set_fg(pal.heat(0.8));
                cell.set_bg(ratatui::style::Color::Reset);
            } else {
                blank(cell);
            }
        }
    }
}

/// The whole frame collapses into the center point and winks out.
fn draw_implode(f: &mut Frame, area: Rect, pal: &Palette, progress: f32) {
    let buf = f.buffer_mut();
    let mut snap: Vec<Vec<(String, ratatui::style::Color, ratatui::style::Color)>> = Vec::new();
    for y in area.y..area.y + area.height {
        let mut row = Vec::new();
        for x in area.x..area.x + area.width {
            let cell = &buf[(x, y)];
            row.push((cell.symbol().to_string(), cell.fg, cell.bg));
        }
        snap.push(row);
    }
    let cx = area.width as f32 / 2.0;
    let cy = area.height as f32 / 2.0;
    let scale = 1.0 - progress * progress; // accelerate inward
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            if let Some(cell) = buf.cell_mut((x, y)) {
                blank(cell);
            }
        }
    }
    for (yi, row) in snap.iter().enumerate() {
        for (xi, (sym, fg, bg)) in row.iter().enumerate() {
            if sym == " " {
                continue;
            }
            let nx = cx + (xi as f32 - cx) * scale;
            let ny = cy + (yi as f32 - cy) * scale;
            if let Some(cell) = buf.cell_mut((area.x + nx as u16, area.y + ny as u16)) {
                cell.set_symbol(sym);
                cell.set_fg(*fg);
                cell.set_bg(*bg);
            }
        }
    }
    // hot core flare right at the end
    if progress > 0.75 {
        let flare = (progress - 0.75) * 4.0;
        let radius = (1.0 - flare) * 3.0 + 0.5;
        for k in 0..16 {
            let a = k as f32 / 16.0 * std::f32::consts::TAU;
            let px = cx + a.cos() * radius * 2.0;
            let py = cy + a.sin() * radius;
            if px >= 0.0 && py >= 0.0 {
                if let Some(cell) = buf.cell_mut((area.x + px as u16, area.y + py as u16)) {
                    cell.set_char('✦');
                    cell.set_fg(pal.heat(0.9));
                }
            }
        }
    }
}

/// A diagonal front sweeps across, erasing everything behind a glowing edge.
fn draw_wipe(f: &mut Frame, area: Rect, pal: &Palette, progress: f32) {
    let buf = f.buffer_mut();
    let w = area.width as f32;
    let h = area.height as f32;
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let d = ((x - area.x) as f32 / w + (y - area.y) as f32 / h) / 2.0;
            let front = progress * 1.15 - 0.05;
            if d < front - 0.04 {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    blank(cell);
                }
            } else if d < front {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    let e = (front - d) / 0.04;
                    cell.set_char(if e > 0.6 { '░' } else { '▒' });
                    cell.set_fg(pal.heat(1.0 - e * 0.5));
                    cell.set_bg(ratatui::style::Color::Reset);
                }
            }
        }
    }
}

// ── scope ───────────────────────────────────────────────────────────────────

const SCOPE_WINDOW: usize = 2400;

pub fn draw_scope(f: &mut Frame, area: Rect, app: &App, with_block: bool) {
    let pal = app.palette();
    let samples = &app.scope_buf;
    let (pts, y_bound) = if samples.is_empty() {
        (vec![(0.0, 0.0), (SCOPE_WINDOW as f64, 0.0)], 1.0)
    } else {
        let take = SCOPE_WINDOW.min(samples.len());
        let region = &samples[samples.len() - take..];
        let offset = trigger_offset(region);
        let slice = &region[offset..];
        let peak = slice.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let bound = peak.clamp(0.08, 1.0) as f64 * 1.15;
        (
            slice
                .iter()
                .enumerate()
                .map(|(i, &s)| (i as f64, s as f64))
                .collect(),
            bound,
        )
    };
    let dataset = Dataset::default()
        .marker(symbols::Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(pal.hot()))
        .data(&pts);
    let mut chart = Chart::new(vec![dataset])
        .x_axis(Axis::default().bounds([0.0, SCOPE_WINDOW as f64]))
        .y_axis(Axis::default().bounds([-y_bound, y_bound]));
    if with_block {
        chart = chart.block(
            Block::default()
                .borders(ratatui::widgets::Borders::TOP)
                .border_set(super::pixel::FRAME)
                .border_style(Style::default().fg(theme::PANEL)),
        );
    }
    f.render_widget(chart, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// Every finish effect, every seed shape, down to degenerate window sizes:
    /// the per-cell polar math must stay inside the buffer, and at mid-play a
    /// normal-sized frame must actually have something on it.
    #[test]
    fn finish_effects_paint_and_stay_in_bounds() {
        for fx in FinishFx::ALL {
            for (w, h) in [(1, 1), (3, 2), (7, 5), (80, 24)] {
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                for step in 0..=10 {
                    let seed = step * 977 + fx.name().len() as u32;
                    term.draw(|f| {
                        let area = f.area();
                        draw_finish(f, area, &theme::PALETTES[0], step as f32 / 10.0, fx, seed)
                    })
                    .unwrap();
                }
                if (w, h) == (80, 24) {
                    let painted = term
                        .backend()
                        .buffer()
                        .content()
                        .iter()
                        .any(|c| c.symbol() != " ");
                    assert!(painted, "{} drew an empty frame", fx.name());
                }
            }
        }
    }

    #[test]
    fn finish_names_round_trip() {
        for fx in FinishFx::ALL {
            assert!(FinishFx::from_name(fx.name()) == Some(fx));
        }
        assert!(FinishFx::from_name("random").is_none());
        assert_eq!(finish_choices().len(), FinishFx::ALL.len() + 1);
    }
}
