//! The visualizers, drawn on the CPU into an RGBA image that Rune streams to
//! the GPU. A capsule is a few tens of thousands of pixels, so this costs next
//! to nothing, and it means every view is ours down to the pixel: no terminal
//! cells, no glyph tricks, real antialiasing and real glow.
//!
//! Nothing here knows about Rune or windows. `Signal` turns audio into the
//! handful of smoothed numbers the views read, `render` turns those into
//! pixels, and both are plain functions that tests can call.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use wrat_core::dsp::{self, Spectro};
use wrat_core::noise::cell_noise;
use wrat_core::palette::Palette;

/// Every view, in the order settings cycles through them.
pub const VIEWS: [(&str, &str); 12] = [
    ("wave", "Wave"),
    ("bars", "Bars"),
    ("aura", "Aura"),
    ("scope", "Scope"),
    ("waterfall", "Waterfall"),
    ("pixel", "Pixel"),
    ("ridge", "Ridge"),
    ("rings", "Rings"),
    ("lissa", "Lissa"),
    ("swarm", "Swarm"),
    ("plasma", "Plasma"),
    ("warp", "Warp"),
];

/// The celebrations `render_done` can draw when a take lands.
pub const DONE_FX: [(&str, &str); 4] = [("rings", "Rings"), ("bloom", "Bloom"), ("ripple", "Ripple"), ("spiral", "Spiral")];

const BANDS: usize = 48;
/// One envelope bar per this many seconds of sound.
const ENV_STEP: f32 = 0.07;
const ENV_KEEP: usize = 400;
const WATER_KEEP: usize = 360;
/// One ridge line per this many seconds of sound.
const RIDGE_STEP: f32 = 0.08;
const RIDGE_KEEP: usize = 40;
/// Points around the ring, and along the Lissajous trace.
const RING: usize = 256;
const LISSA: usize = 360;
/// The ring leaves a ghost of itself this often, and keeps this many.
const GHOST_STEP: f32 = 0.11;
const GHOSTS: usize = 4;
const MOTES: usize = 240;
const STARS: usize = 400;

/// One particle of the swarm, in a disc of radius 1 around the origin.
#[derive(Clone, Copy, Debug)]
pub struct Mote {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    /// How fast it has been moving lately, 0..1: fast particles draw hotter.
    pub heat: f32,
}

impl Mote {
    /// Where particle `id` likes to orbit. Every particle has its own radius,
    /// which is what keeps the cloud from settling into a single ring.
    fn home(id: u16) -> f32 {
        0.05 + 0.62 * cell_noise(id, 111, 1).powf(0.75)
    }

    fn born(id: u16) -> Mote {
        let (sin, cos) = (cell_noise(id, 91, 1) * TAU).sin_cos();
        let r = Mote::home(id);
        Mote { x: cos * r, y: sin * r, vx: 0.0, vy: 0.0, heat: 0.0 }
    }
}

/// A star for warp: where it sits across the view (-1..1 each way) and how far
/// off it still is (1 = far away, 0 = at your nose).
fn star(id: u16, birth: u32, z: f32) -> [f32; 3] {
    [cell_noise(id, 131, birth) * 2.0 - 1.0, cell_noise(id, 137, birth) * 2.0 - 1.0, z]
}

/// Some stars are nearer the flight path than others and pass faster.
fn star_pace(id: usize) -> f32 {
    0.6 + 0.8 * cell_noise(id as u16, 139, 1)
}

/// What the views draw from: one signal, analysed and smoothed.
pub struct Signal {
    spectro: Spectro,
    /// Log-frequency bands, fast attack and slow decay, 0..1.
    pub bands: Vec<f32>,
    /// Falling peak caps over `bands`.
    pub peaks: Vec<f32>,
    /// Instant level with a quick fall, and the same eased over ~a second.
    pub level: f32,
    pub level_soft: f32,
    /// Loudness history, oldest first, one entry per `ENV_STEP`.
    pub envelope: VecDeque<f32>,
    /// How far into the next envelope step we are, 0..1 (smooth scrolling).
    pub env_phase: f32,
    env_peak: f32,
    /// Band snapshots for the waterfall, oldest first.
    pub water: VecDeque<Vec<f32>>,
    /// The most recent samples, for the scope.
    pub wave: Vec<f32>,
    /// Animation time in seconds, advanced by `feed`.
    pub t: f32,
    since_fft: f32,
    /// `level` eased over a couple of seconds, for views that wash the whole
    /// area and would strobe if they followed speech syllable by syllable.
    pub level_slow: f32,
    /// Smoothed band snapshots for the ridge plot, oldest first, one per
    /// `RIDGE_STEP`, and how far into the next step we are, 0..1.
    pub ridge: VecDeque<Vec<f32>>,
    pub ridge_phase: f32,
    /// One steady stretch of waveform, scaled to the voice and eased between
    /// frames: what rings wraps around its circle.
    pub ring: Vec<f32>,
    /// Older copies of `ring`, oldest first, and how far into the next
    /// `GHOST_STEP` we are, 0..1.
    pub ring_ghosts: VecDeque<Vec<f32>>,
    pub ghost_phase: f32,
    /// The Lissajous trace: the signal against itself a moment later.
    pub lissa: Vec<[f32; 2]>,
    pub swarm: Vec<Mote>,
    /// Warp's stars, see `star`, and how many have been born so far.
    pub stars: Vec<[f32; 3]>,
    births: u32,
    /// Angles that turn faster when you are louder. Added up frame by frame:
    /// `t * speed` would make the figure jump whenever the speed changes.
    pub spin: f32,
    pub twirl: f32,
    pub swirl: f32,
}

impl Signal {
    pub fn new(sample_rate: u32) -> Signal {
        Signal {
            spectro: Spectro::new(sample_rate),
            bands: vec![0.0; BANDS],
            peaks: vec![0.0; BANDS],
            level: 0.0,
            level_soft: 0.0,
            envelope: VecDeque::new(),
            env_phase: 0.0,
            env_peak: 0.0,
            water: VecDeque::new(),
            wave: Vec::new(),
            t: 0.0,
            since_fft: 1.0,
            level_slow: 0.0,
            ridge: VecDeque::new(),
            ridge_phase: 0.0,
            ring: vec![0.0; RING],
            ring_ghosts: VecDeque::new(),
            ghost_phase: 0.0,
            lissa: vec![[0.0; 2]; LISSA],
            swarm: (0..MOTES).map(|i| Mote::born(i as u16)).collect(),
            stars: (0..STARS).map(|i| star(i as u16, 0, 0.03 + 0.97 * cell_noise(i as u16, 133, 0))).collect(),
            births: 0,
            spin: 0.0,
            twirl: 0.0,
            swirl: 0.0,
        }
    }

    pub fn reset(&mut self, sample_rate: u32) {
        *self = Signal::new(sample_rate);
    }

    /// Advance by `dt` seconds with the latest audio. `raw` is the peak level
    /// of the newest buffer, 0..1.
    pub fn feed(&mut self, samples: &VecDeque<f32>, raw: f32, dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.t += dt;
        // Speech peaks sit around 0.1-0.3 of full scale; a square root spreads
        // that over the range a meter can show.
        let loud = raw.clamp(0.0, 1.0).sqrt();
        let fall = 0.5f32.powf(dt / 0.09);
        self.level = loud.max(self.level * fall);
        self.level_soft += (self.level - self.level_soft) * (1.0 - 0.5f32.powf(dt / 0.35));

        self.env_peak = self.env_peak.max(self.level);
        self.env_phase += dt / ENV_STEP;
        while self.env_phase >= 1.0 {
            self.env_phase -= 1.0;
            self.envelope.push_back(self.env_peak);
            self.env_peak = self.level * 0.6;
            if self.envelope.len() > ENV_KEEP {
                self.envelope.pop_front();
            }
        }

        // The spectrum at 30 Hz is plenty; the bands ease between frames.
        self.since_fft += dt;
        if self.since_fft >= 1.0 / 30.0 {
            self.since_fft = 0.0;
            self.spectro.push(samples);
            // Only the newest column is ever read, don't hoard the rest.
            while self.spectro.cols.len() > 1 {
                self.spectro.cols.pop_front();
            }
            if let Some(col) = self.spectro.cols.back() {
                let fresh = dsp::bands(col, BANDS, self.spectro.sample_rate);
                for (i, v) in fresh.iter().enumerate() {
                    let cur = self.bands[i];
                    self.bands[i] = if *v > cur { cur + (v - cur) * 0.6 } else { cur * 0.84 };
                    self.peaks[i] = (self.peaks[i] - 0.02).max(self.bands[i]);
                }
                self.water.push_back(fresh);
                if self.water.len() > WATER_KEEP {
                    self.water.pop_front();
                }
            }
            let take = 1600.min(samples.len());
            self.wave.clear();
            self.wave.extend(samples.iter().skip(samples.len() - take));
            self.trace();
        }

        // A stalled frame must not fling the particles or flood the histories.
        let dt = dt.min(0.25);
        self.level_slow += (self.level - self.level_slow) * (1.0 - 0.5f32.powf(dt / 1.2));
        self.spin = (self.spin + (0.5 + 4.5 * self.level_soft) * dt) % TAU;
        self.twirl = (self.twirl + (0.3 + 1.8 * self.level_soft) * dt) % TAU;
        // Plasma reads this times 0.8, 1.4 and 2.6; five turns is where all of
        // those come back to where they started.
        self.swirl = (self.swirl + (0.2 + 0.9 * self.level_slow) * dt) % (5.0 * TAU);

        self.ridge_phase += dt / RIDGE_STEP;
        while self.ridge_phase >= 1.0 {
            self.ridge_phase -= 1.0;
            let mut line = if self.ridge.len() >= RIDGE_KEEP { self.ridge.pop_front().unwrap_or_default() } else { Vec::new() };
            line.clone_from(&self.bands);
            self.ridge.push_back(line);
        }
        self.ghost_phase += dt / GHOST_STEP;
        while self.ghost_phase >= 1.0 {
            self.ghost_phase -= 1.0;
            let mut ghost = if self.ring_ghosts.len() >= GHOSTS { self.ring_ghosts.pop_front().unwrap_or_default() } else { Vec::new() };
            ghost.clone_from(&self.ring);
            self.ring_ghosts.push_back(ghost);
        }

        let steps = (dt * 60.0).ceil().clamp(1.0, 15.0);
        for _ in 0..steps as usize {
            self.stir(dt / steps);
        }

        let cruise = self.cruise();
        for (i, s) in self.stars.iter_mut().enumerate() {
            s[2] -= cruise * star_pace(i) * dt;
            if s[2] < 0.02 || !s[2].is_finite() {
                self.births = self.births.wrapping_add(1);
                *s = star(i as u16, self.births, 1.0);
            }
        }
    }

    /// How fast warp flies, in view depths per second.
    fn cruise(&self) -> f32 {
        0.035 + 0.5 * self.level_soft
    }

    /// Refresh what rings and lissa draw from the newest waveform. Both start
    /// at the scope's trigger, so the figures hold still instead of swimming.
    fn trace(&mut self) {
        let n = self.wave.len();
        if n < 64 {
            return;
        }
        let start = dsp::trigger_offset(&self.wave);
        let span = (n - start).min(n / 2).max(2);
        let gain = 0.85 / (self.level_soft * self.level_soft * 1.4).max(0.02);
        let wave = &self.wave;
        let at = |i: usize| wave[i.min(n - 1)] * gain;

        // Tilt the stretch so its two ends meet and the ring closes.
        let seam = at(start + span - 1) - at(start);
        for (i, v) in self.ring.iter_mut().enumerate() {
            let a = start + i * span / RING;
            let b = (start + (i + 1) * span / RING).max(a + 1);
            let mean = (a..b).map(at).sum::<f32>() / (b - a) as f32;
            let fresh = (mean - seam * i as f32 / (RING - 1) as f32).clamp(-1.0, 1.0);
            *v += (fresh - *v) * 0.5;
        }

        // A quarter period of a speaking voice, give or take: a pure tone
        // would draw a circle, the overtones fold it into loops. The hiss on
        // top would turn the loops into scribble, so it is averaged away.
        let rate = self.spectro.sample_rate as usize;
        let delay = (rate / 600).clamp(1, 96);
        let blur = (rate / 1600).max(1);
        let stride = ((n - start).saturating_sub(delay + blur) / LISSA).clamp(1, (rate / 16_000).max(1));
        let calm = |k: usize| (k..k + blur).map(|i| wave[i.min(n - 1)]).sum::<f32>() / blur as f32;
        let mut fresh = [[0.0f32; 2]; LISSA];
        let mut mean = [0.0f32; 2];
        for (i, p) in fresh.iter_mut().enumerate() {
            let k = start + i * stride;
            *p = [calm(k), calm(k + delay)];
            mean = [mean[0] + p[0] / LISSA as f32, mean[1] + p[1] / LISSA as f32];
        }
        // Centred and sized to fill the view, down to a floor: room noise
        // should stay a speck rather than be blown up into a figure.
        let peak = fresh.iter().map(|p| (p[0] - mean[0]).powi(2) + (p[1] - mean[1]).powi(2)).fold(0.0f32, f32::max).sqrt();
        let fit = 1.0 / peak.max(0.012);
        for (p, f) in self.lissa.iter_mut().zip(&fresh) {
            p[0] += ((f[0] - mean[0]) * fit - p[0]) * 0.5;
            p[1] += ((f[1] - mean[1]) * fit - p[1]) * 0.5;
        }
    }

    /// Move the swarm on by `h` seconds. Each particle is drawn toward its own
    /// orbit, carried round it, nudged by slow noise, and thrown outward when
    /// the voice rises; the rim of the disc is a wall.
    fn stir(&mut self, h: f32) {
        let breathe = 1.0 + 0.05 * (self.t * 0.37).sin() + 0.45 * self.level_soft;
        let punch = (self.level - self.level_soft).max(0.0);
        let turn = 0.22 + 1.5 * self.level_soft;
        let wander = 0.12 + 0.9 * self.level;
        let beat = self.t * 0.8;
        let (key, blend) = (beat as u32, smooth(0.0, 1.0, beat.fract()));
        let cool = 1.0 - 0.5f32.powf(h / 0.2);
        for (i, m) in self.swarm.iter_mut().enumerate() {
            let id = i as u16;
            let pace = 0.5 + 1.1 * cell_noise(id, 117, 1);
            let way = if cell_noise(id, 113, 1) < 0.72 { 1.0 } else { -1.0 };
            // A few are thrown far by a shout, most only a little, so the
            // middle of the cloud never empties.
            let keen = 0.25 + 1.5 * cell_noise(id, 119, 1).powi(2);
            let drift = |salt: u16| {
                let (a, b) = (cell_noise(id, salt, key), cell_noise(id, salt, key.wrapping_add(1)));
                a + (b - a) * blend - 0.5
            };

            let dist = (m.x * m.x + m.y * m.y).sqrt().max(1e-3);
            let (ux, uy) = (m.x / dist, m.y / dist);
            // The spring stiffens for a particle that has overshot its orbit,
            // so a shout spreads the cloud instead of piling it on the wall.
            let off = (Mote::home(id) * breathe).min(0.9) - dist;
            let pull = off * (5.0 + 30.0 * (-off).max(0.0)) + punch * keen * 12.0;
            let orbit = way * pace * turn * dist;
            m.vx += (ux * pull + (-uy * orbit - m.vx) * 2.2 + drift(121) * wander) * h;
            m.vy += (uy * pull + (ux * orbit - m.vy) * 2.2 + drift(127) * wander) * h;
            m.x += m.vx * h;
            m.y += m.vy * h;

            let far = (m.x * m.x + m.y * m.y).sqrt();
            if far > 1.0 {
                m.x /= far;
                m.y /= far;
                let out = m.vx * m.x + m.vy * m.y;
                if out > 0.0 {
                    m.vx -= 1.5 * out * m.x;
                    m.vy -= 1.5 * out * m.y;
                }
            }
            if !(m.x.is_finite() && m.y.is_finite() && m.vx.is_finite() && m.vy.is_finite()) {
                *m = Mote::born(id);
            }
            let speed = (m.vx * m.vx + m.vy * m.vy).sqrt();
            m.heat += ((speed * 1.4).min(1.0) - m.heat) * cool;
        }
    }

    /// The envelope `back` steps ago (0 = the bar still growing).
    fn env(&self, back: usize) -> f32 {
        if back == 0 {
            return self.env_peak;
        }
        self.envelope.len().checked_sub(back).and_then(|i| self.envelope.get(i)).copied().unwrap_or(0.0)
    }
}

/// A premultiplied float canvas. Float so that glow can add up past white and
/// be clamped once at the end, premultiplied so that blending is one line.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    px: Vec<[f32; 4]>,
}

fn rgb(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

fn smooth(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0.0; 4]; w * h] }
    }

    #[inline]
    fn over(&mut self, x: usize, y: usize, c: [f32; 3], a: f32) {
        if a <= 0.0 || x >= self.w || y >= self.h {
            return;
        }
        let a = a.min(1.0);
        let p = &mut self.px[y * self.w + x];
        let k = 1.0 - a;
        *p = [c[0] * a + p[0] * k, c[1] * a + p[1] * k, c[2] * a + p[2] * k, a + p[3] * k];
    }

    /// Light on top of what is there: colour adds, coverage grows.
    #[inline]
    fn glow(&mut self, x: usize, y: usize, c: [f32; 3], a: f32) {
        if a <= 0.0 || x >= self.w || y >= self.h {
            return;
        }
        let p = &mut self.px[y * self.w + x];
        *p = [p[0] + c[0] * a, p[1] + c[1] * a, p[2] + c[2] * a, (p[3] + a).min(1.0)];
    }

    /// One piece of a glowing line from `a` to `b`: a solid core `half` wide
    /// each side and a halo fading out to `reach`, with their two strengths in
    /// `alpha`. The colour runs from `ca` at `a` to `cb` at `b`.
    #[allow(clippy::too_many_arguments)]
    fn stroke(&mut self, a: [f32; 2], b: [f32; 2], half: f32, reach: f32, alpha: [f32; 2], ca: [f32; 3], cb: [f32; 3]) {
        let d = [b[0] - a[0], b[1] - a[1]];
        let len2 = d[0] * d[0] + d[1] * d[1];
        let inv = if len2 > 1e-6 { 1.0 / len2 } else { 0.0 };
        let reach = reach.max(half + 1.0);
        let fall = 1.0 / (reach * reach);
        let dc = [cb[0] - ca[0], cb[1] - ca[1], cb[2] - ca[2]];
        let ya = (a[1].min(b[1]) - reach).floor().max(0.0) as usize;
        let yb = ((a[1].max(b[1]) + reach).ceil().max(0.0) as usize).min(self.h);
        for y in ya..yb {
            let wy = y as f32 + 0.5 - a[1];
            let (xa, xb) = row_span(a, d, y as f32 + 0.5, reach, self.w);
            if xa >= xb {
                continue;
            }
            let mut wx = xa as f32 + 0.5 - a[0];
            for p in &mut self.px[y * self.w + xa..y * self.w + xb] {
                let t = ((wx * d[0] + wy * d[1]) * inv).max(0.0).min(1.0);
                let (ex, ey) = (wx - d[0] * t, wy - d[1] * t);
                wx += 1.0;
                let soft = 1.0 - (ex * ex + ey * ey) * fall;
                if soft <= 0.0 {
                    continue;
                }
                let core = (half + 0.5 - reach * (1.0 - soft).sqrt()).max(0.0).min(1.0);
                let strength = (core * alpha[0] + (1.0 - core) * soft * soft * alpha[1]).min(1.0);
                // Keep whichever is stronger, what is there or this: a line is
                // drawn as overlapping pieces, and they must not double up.
                if strength > p[3] {
                    *p = [(ca[0] + dc[0] * t) * strength, (ca[1] + dc[1] * t) * strength, (ca[2] + dc[2] * t) * strength, strength];
                }
            }
        }
    }

    /// A streak of light that swells from a thin, faint tail to a round head
    /// of radius `r`. Light adds up, so streaks that cross get brighter.
    fn streak(&mut self, tail: [f32; 2], head: [f32; 2], r: f32, c: [f32; 3], alpha: f32) {
        let d = [head[0] - tail[0], head[1] - tail[1]];
        let len2 = d[0] * d[0] + d[1] * d[1];
        let inv = if len2 > 1e-6 { 1.0 / len2 } else { 0.0 };
        let reach = r + 1.0;
        let ya = (tail[1].min(head[1]) - reach).floor().max(0.0) as usize;
        let yb = ((tail[1].max(head[1]) + reach).ceil().max(0.0) as usize).min(self.h);
        for y in ya..yb {
            let py = y as f32 + 0.5;
            let (xa, xb) = row_span(tail, d, py, reach, self.w);
            for x in xa..xb {
                let px = x as f32 + 0.5;
                let t = (((px - tail[0]) * d[0] + (py - tail[1]) * d[1]) * inv).clamp(0.0, 1.0);
                let (ex, ey) = (px - tail[0] - d[0] * t, py - tail[1] - d[1] * t);
                let cover = (r * (0.3 + 0.7 * t) + 0.5 - (ex * ex + ey * ey).sqrt()).clamp(0.0, 1.0);
                self.glow(x, y, c, cover * alpha * (0.08 + 0.92 * t * t));
            }
        }
    }

    /// A round dot of radius `r` inside a soft halo out to `reach`.
    fn spot(&mut self, at: [f32; 2], r: f32, reach: f32, c: [f32; 3], alpha: f32, halo: f32) {
        let reach = reach.max(r + 1.0);
        let fall = 1.0 / (reach * reach);
        let edge = (r + 1.0) * (r + 1.0);
        let xa = (at[0] - reach).floor().max(0.0) as usize;
        let xb = ((at[0] + reach).ceil().max(0.0) as usize).min(self.w);
        let ya = (at[1] - reach).floor().max(0.0) as usize;
        let yb = ((at[1] + reach).ceil().max(0.0) as usize).min(self.h);
        for y in ya..yb {
            let dy = y as f32 + 0.5 - at[1];
            for x in xa..xb {
                let dx = x as f32 + 0.5 - at[0];
                let d2 = dx * dx + dy * dy;
                let soft = 1.0 - d2 * fall;
                if soft <= 0.0 {
                    continue;
                }
                self.glow(x, y, c, soft * soft * halo);
                if d2 < edge {
                    self.over(x, y, c, (r + 0.5 - d2.sqrt()).clamp(0.0, 1.0) * alpha);
                }
            }
        }
    }

    /// A rounded bar, antialiased from its distance field. The colour may vary
    /// down the bar: `color` gets 0.0 at the top and 1.0 at the bottom.
    pub fn bar(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, alpha: f32, color: impl Fn(f32) -> [f32; 3]) {
        if x1 <= x0 || y1 <= y0 || alpha <= 0.0 {
            return;
        }
        let r = radius.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0);
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
        let xa = (x0.floor().max(0.0)) as usize;
        let xb = (x1.ceil().min(self.w as f32)) as usize;
        let ya = (y0.floor().max(0.0)) as usize;
        let yb = (y1.ceil().min(self.h as f32)) as usize;
        for y in ya..yb {
            let py = y as f32 + 0.5;
            let c = color(((py - y0) / (y1 - y0)).clamp(0.0, 1.0));
            for x in xa..xb {
                let px = x as f32 + 0.5;
                let dx = ((px - cx).abs() - hx).max(0.0);
                let dy = ((py - cy).abs() - hy).max(0.0);
                let d = (dx * dx + dy * dy).sqrt() - r;
                self.over(x, y, c, (0.5 - d).clamp(0.0, 1.0) * alpha);
            }
        }
    }

    /// Straight-alpha sRGB bytes, the format `rune::Pixels` takes.
    pub fn into_rgba(self) -> Vec<u8> {
        // Most of a frame is empty, and empty is what the buffer starts as.
        let mut out = vec![0u8; self.px.len() * 4];
        for (p, o) in self.px.iter().zip(out.chunks_exact_mut(4)) {
            let a = p[3].min(1.0);
            if a > 0.001 {
                // Float to byte casts clamp, so glow past white needs no care.
                let k = 255.0 / a;
                o[0] = (p[0] * k + 0.5) as u8;
                o[1] = (p[1] * k + 0.5) as u8;
                o[2] = (p[2] * k + 0.5) as u8;
                o[3] = (a * 255.0 + 0.5) as u8;
            }
        }
        out
    }
}

/// The stretch of pixel row `py` that lies within `reach` of the segment that
/// starts at `a` and runs along `d`, so lines only visit the pixels near them.
#[inline]
fn row_span(a: [f32; 2], d: [f32; 2], py: f32, reach: f32, w: usize) -> (usize, usize) {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    if d[1].abs() > 1e-3 {
        let (u, v) = ((py - reach - a[1]) / d[1], (py + reach - a[1]) / d[1]);
        t0 = u.min(v).clamp(0.0, 1.0);
        t1 = u.max(v).clamp(0.0, 1.0);
    }
    let (x0, x1) = (a[0] + d[0] * t0, a[0] + d[0] * t1);
    let lo = (x0.min(x1) - reach).floor().max(0.0) as usize;
    let hi = ((x0.max(x1) + reach).ceil().max(0.0) as usize).min(w);
    (lo, hi)
}

/// How far apart two points are, give or take: the larger of the two offsets.
#[inline]
fn far(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}

/// The palette as a table: `Palette::rgb` walks its stops, which is too slow
/// to do for every pixel of a large view.
struct Lut([[f32; 3]; 256]);

impl Lut {
    fn new(pal: &Palette) -> Lut {
        let mut table = [[0.0; 3]; 256];
        for (i, c) in table.iter_mut().enumerate() {
            *c = rgb(pal.rgb(i as f32 / 255.0));
        }
        Lut(table)
    }

    #[inline]
    fn at(&self, t: f32) -> [f32; 3] {
        self.0[((t * 255.0 + 0.5) as usize).min(255)]
    }
}

/// A smooth curve through evenly spaced values, read at a fractional index.
#[inline]
fn curve(v: &[f32], at: f32) -> f32 {
    let (i, f) = (at as usize, at.fract());
    let get = |k: usize| v[(i + k).saturating_sub(1).min(v.len() - 1)];
    let (a, b, c, d) = (get(0), get(1), get(2), get(3));
    b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
}

/// Fill the canvas from two values that `node` works out on a grid `cell`
/// pixels wide and that are blended in between, with `shade` turning them
/// into a premultiplied colour. For soft effects that cover the whole area,
/// where the trigonometry is too slow to do for every pixel.
fn wash(c: &mut Canvas, cell: usize, node: impl Fn(f32, f32) -> [f32; 2], shade: impl Fn([f32; 2]) -> [f32; 4]) {
    let (w, h) = (c.w, c.h);
    let (gw, gh) = (w.div_ceil(cell) + 1, h.div_ceil(cell) + 1);
    let mut grid = Vec::with_capacity(gw * gh);
    for gy in 0..gh {
        for gx in 0..gw {
            grid.push(node((gx * cell) as f32, (gy * cell) as f32));
        }
    }
    let step = 1.0 / cell as f32;
    let mut row = vec![[0.0f32; 2]; gw];
    for y in 0..h {
        let (gy, fy) = (y / cell, ((y % cell) as f32 + 0.5) * step);
        let (above, below) = (&grid[gy * gw..(gy + 1) * gw], &grid[(gy + 1) * gw..(gy + 2) * gw]);
        for ((r, a), b) in row.iter_mut().zip(above).zip(below) {
            *r = [a[0] + (b[0] - a[0]) * fy, a[1] + (b[1] - a[1]) * fy];
        }
        for (gx, run) in c.px[y * w..(y + 1) * w].chunks_mut(cell).enumerate() {
            let (a, b) = (row[gx], row[gx + 1]);
            let d = [(b[0] - a[0]) * step, (b[1] - a[1]) * step];
            let mut v = [a[0] + d[0] * 0.5, a[1] + d[1] * 0.5];
            for p in run {
                *p = shade(v);
                v = [v[0] + d[0], v[1] + d[1]];
            }
        }
    }
}

/// How many particles suit this canvas: one per `per` square points, up to
/// `most`, and never so few that a small capsule looks abandoned.
fn crowd(c: &Canvas, scale: f32, per: f32, most: usize) -> usize {
    let points = (c.w * c.h) as f32 / (scale * scale).max(0.01);
    ((points / per) as usize).clamp(most / 5, most)
}

/// Draw `view` into a `w` x `h` image. `scale` is device pixels per point, so
/// a bar is the same size on a Retina display as on a plain one.
pub fn render(view: &str, s: &Signal, pal: &Palette, w: usize, h: usize, scale: f32) -> Vec<u8> {
    let mut c = Canvas::new(w.max(1), h.max(1));
    match view {
        "bars" => bars(&mut c, s, pal, scale),
        "aura" => aura(&mut c, s, pal, scale),
        "scope" => scope(&mut c, s, pal, scale),
        "waterfall" => waterfall(&mut c, s, pal, scale),
        "pixel" => pixel(&mut c, s, pal, scale),
        "ridge" => ridge(&mut c, s, pal, scale),
        "rings" => rings(&mut c, s, pal, scale),
        "lissa" => lissa(&mut c, s, pal, scale),
        "swarm" => swarm(&mut c, s, pal, scale),
        "plasma" => plasma(&mut c, s, pal, scale),
        "warp" => warp(&mut c, s, pal, scale),
        _ => wave(&mut c, s, pal, scale),
    }
    c.into_rgba()
}

/// Draw one frame of the celebration `fx` for a take that just landed.
/// `progress` runs 0..1 over about 0.9 seconds: it opens from the middle,
/// fills out, and is gone again by 1.0. `seed` varies the details, so two
/// takes in a row don't get the same one. Meant to be laid over a view.
pub fn render_done(fx: &str, progress: f32, seed: u32, pal: &Palette, w: usize, h: usize, scale: f32) -> Vec<u8> {
    let mut c = Canvas::new(w.max(1), h.max(1));
    let p = progress.clamp(0.0, 1.0);
    let fade = 1.0 - smooth(0.5, 1.0, p);
    // Not `fade <= 0.0`: a progress that isn't a number must draw nothing too.
    if fade > 0.0 {
        let d = Done::new(&c, p, fade, seed, pal, scale);
        match fx {
            "bloom" => done_bloom(&mut c, &d),
            "ripple" => done_ripple(&mut c, &d),
            "spiral" => done_spiral(&mut c, &d),
            _ => done_rings(&mut c, &d),
        }
    }
    c.into_rgba()
}

/// What the celebrations share: where the middle is, how far the corners
/// are, how far the front has got, and the dice rolled from the seed.
struct Done {
    mid: [f32; 2],
    far: f32,
    lead: f32,
    p: f32,
    fade: f32,
    seed: u32,
    scale: f32,
    cell: usize,
    lut: Lut,
}

impl Done {
    fn new(c: &Canvas, p: f32, fade: f32, seed: u32, pal: &Palette, scale: f32) -> Done {
        let (w, h) = (c.w as f32, c.h as f32);
        let far = (w * w + h * h).sqrt() / 2.0;
        Done {
            mid: [w / 2.0, h / 2.0],
            far,
            // Out of the middle quickly, then easing into the corners.
            lead: (1.0 - (1.0 - p).powf(2.4)) * far * 1.08,
            p,
            fade,
            seed,
            scale,
            cell: (c.w.min(c.h) / 48).clamp(3, 6),
            lut: Lut::new(pal),
        }
    }

    /// The seed's roll for detail `k`, 0..1.
    fn roll(&self, k: u16) -> f32 {
        cell_noise(k, 211, self.seed)
    }

    /// 1 behind the front, 0 ahead of it, soft over `width` pixels.
    #[inline]
    fn reached(&self, r: f32, width: f32) -> f32 {
        ((self.lead - r) / width).clamp(0.0, 1.0)
    }

    #[inline]
    fn paint(&self, tone: f32, alpha: f32) -> [f32; 4] {
        let (c, a) = (self.lut.at(tone), (alpha * self.fade).clamp(0.0, 1.0));
        [c[0] * a, c[1] * a, c[2] * a, a]
    }
}

/// Rings chasing each other out from the middle, like a stone in a pond.
fn done_rings(c: &mut Canvas, d: &Done) {
    let count = 2 + (d.roll(0) * 3.0) as usize;
    let tint = d.roll(1) * 0.22;
    let (sin, cos) = (d.roll(2) * TAU).sin_cos();
    let half = d.scale * (0.7 + 1.8 * (1.0 - d.p));
    let reach = half + 7.0 * d.scale;
    let outer = d.lead + reach;
    wash(
        c,
        d.cell,
        |x, y| {
            let (dx, dy) = (x - d.mid[0], y - d.mid[1]);
            let r = (dx * dx + dy * dy).sqrt();
            // The second value leans the colour to one side of each ring.
            [r, (dx * cos + dy * sin) / r.max(1.0)]
        },
        |v| {
            let r = v[0];
            if r > outer {
                return [0.0; 4];
            }
            // A faint disc behind the rings, so the middle isn't a hole.
            let (mut alpha, mut tone) = (0.06 * d.reached(r, d.far * 0.5), 0.85);
            for i in 0..count {
                let k = i as f32;
                let off = (r - d.lead * (1.0 - 0.23 * k)).abs();
                if off < reach {
                    let core = (half * (1.0 - 0.15 * k) + 0.5 - off).clamp(0.0, 1.0);
                    let soft = 1.0 - off / reach;
                    let a = (core * 0.95 + (1.0 - core) * soft * soft * 0.4) * (1.0 - 0.16 * k);
                    if a > alpha {
                        (alpha, tone) = (a, 0.97 - 0.12 * k);
                    }
                }
            }
            d.paint(tone - tint + 0.1 * v[1], alpha)
        },
    );
}

/// A flower opening from the middle: two layers of petals turning against
/// each other.
fn done_bloom(c: &mut Canvas, d: &Done) {
    let petals = (3.0 + (d.roll(0) * 6.0).floor()).min(8.0);
    let way = if d.roll(1) < 0.5 { 1.0 } else { -1.0 };
    let tint = d.roll(2) * 0.2;
    let turn = way * (d.roll(3) * TAU + d.p * 1.6);
    let half = d.scale * (0.6 + 1.2 * (1.0 - d.p));
    let reach = half + 6.0 * d.scale;
    // Distance to a petal outline of size `grow`, in pixels: the outline is
    // r = grow * (0.55 + 0.45 cos(petals * angle)), and dividing by its slope
    // turns "how far off in r" into "how far off".
    let petal = |r: f32, angle: f32, grow: f32, turn: f32| {
        let (sin, cos) = (petals * angle + turn).sin_cos();
        let off = r - grow * (0.55 + 0.45 * cos);
        let slope = grow * 0.45 * petals * sin / r.max(1.0);
        off / (1.0 + slope * slope).sqrt()
    };
    let outer = d.lead + reach;
    wash(
        c,
        d.cell,
        |x, y| {
            let (dx, dy) = (x - d.mid[0], y - d.mid[1]);
            let (r, angle) = ((dx * dx + dy * dy).sqrt(), dy.atan2(dx));
            [petal(r, angle, d.lead, turn), petal(r, angle, d.lead * 0.55, std::f32::consts::PI - turn * 1.7)]
        },
        |v| {
            if v[0] > outer {
                return [0.0; 4];
            }
            let rim = |off: f32| {
                let core = (half + 0.5 - off.abs()).clamp(0.0, 1.0);
                let soft = (1.0 - off.abs() / reach).max(0.0);
                core.max(soft * soft * 0.4)
            };
            let (inside, inner) = ((0.5 - v[0]).clamp(0.0, 1.0), (0.5 - v[1]).clamp(0.0, 1.0));
            let edge = rim(v[0]).max(rim(v[1]) * 0.85);
            let body = 0.1 * inside + 0.1 * inner;
            d.paint(0.74 + 0.06 * inner + 0.22 * edge - tint, body + (0.95 - body) * edge)
        },
    );
}

/// A few drops landing near the middle, their rings crossing as they
/// spread.
fn done_ripple(c: &mut Canvas, d: &Done) {
    let drops = 2 + (d.roll(0) * 3.0) as usize;
    let tint = d.roll(1) * 0.2;
    let unit = d.mid[0].min(d.mid[1]).max(24.0 * d.scale);
    let wave = TAU / (unit * (0.34 + 0.2 * d.roll(2)));
    let mut at = [[0.0f32; 3]; 4];
    for (i, a) in at.iter_mut().enumerate() {
        let (sin, cos) = (cell_noise(i as u16, 223, d.seed) * TAU).sin_cos();
        let off = if i == 0 { 0.0 } else { 0.12 + 0.3 * cell_noise(i as u16, 227, d.seed) };
        *a = [d.mid[0] * (1.0 + cos * off), d.mid[1] * (1.0 + sin * off), cell_noise(i as u16, 229, d.seed) * TAU];
    }
    let half = d.scale * (0.6 + 1.0 * (1.0 - d.p));
    let reach = half + 5.0 * d.scale;
    wash(
        c,
        d.cell,
        |x, y| {
            // How near the nearest crest of any drop is, as a cosine: 1 on a
            // crest, -1 in the trough between two.
            let mut crest = -1.0f32;
            for a in &at[..drops] {
                let r = ((x - a[0]).powi(2) + (y - a[1]).powi(2)).sqrt();
                crest = crest.max((r * wave - d.p * 11.0 + a[2]).cos());
            }
            [crest, ((x - d.mid[0]).powi(2) + (y - d.mid[1]).powi(2)).sqrt()]
        },
        |v| {
            let open = d.reached(v[1], d.far * 0.12);
            if open <= 0.0 {
                return [0.0; 4];
            }
            // From that cosine back to a distance in pixels, near enough.
            let off = (2.0 * (1.0 - v[0])).max(0.0).sqrt() / wave;
            let core = (half + 0.5 - off).clamp(0.0, 1.0);
            let soft = (1.0 - off / reach).max(0.0);
            // Brightest just behind the front, fainter further back.
            let fresh = 0.3 + 0.7 * smooth(d.lead - d.far * 0.8, d.lead, v[1]);
            d.paint(0.82 + 0.16 * core - tint, (core * 0.9 + (1.0 - core) * soft * soft * 0.35) * open * fresh)
        },
    );
}

/// Arms sweeping out of the middle like a pinwheel.
fn done_spiral(c: &mut Canvas, d: &Done) {
    let arms = (2.0 + (d.roll(0) * 4.0).floor()).min(5.0);
    let way = if d.roll(1) < 0.5 { 1.0 } else { -1.0 };
    let tint = d.roll(2) * 0.2;
    let twist = (3.0 + 5.0 * d.roll(3)) / d.far;
    let turn = d.roll(4) * TAU - way * d.p * TAU * 1.1;
    wash(
        c,
        d.cell,
        |x, y| {
            let (dx, dy) = (x - d.mid[0], y - d.mid[1]);
            let r = (dx * dx + dy * dy).sqrt();
            [(arms * dy.atan2(dx) + way * r * twist + turn).cos(), r]
        },
        |v| {
            let open = d.reached(v[1], d.far * 0.25);
            if open <= 0.0 {
                return [0.0; 4];
            }
            let out = v[1] / d.far;
            // Arms are widest at the hub and thin toward their tips, with a
            // bright spine down the middle of each.
            let arm = smooth(0.1 + 0.5 * out, 0.95, v[0]);
            let spine = smooth(0.9, 1.0, v[0]);
            d.paint(0.88 - 0.2 * out + 0.12 * spine - tint, (0.6 * arm + 0.35 * spine) * open)
        },
    );
}

/// Loudness over time as a row of pills, newest on the right. The one you
/// know from every voice memo, and still the clearest "it hears me".
fn wave(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let bar = (3.0 * scale).round().max(2.0);
    let pitch = bar + (2.0 * scale).round().max(1.0);
    let n = (w / pitch).ceil() as usize + 2;
    let min_h = bar;
    for i in 0..n {
        let v = s.env(i);
        // Bars slide left by one pitch per envelope step; the newest one sits
        // at the right edge and grows while it is being measured.
        let right = w - (i as f32 + s.env_phase - 1.0) * pitch;
        let x0 = right - bar;
        if right <= 0.0 {
            break;
        }
        let tall = (min_h + v * (h - min_h)).min(h);
        let y0 = (h - tall) / 2.0;
        // Fade out toward the left edge, where the past scrolls away.
        let fade = smooth(0.0, w * 0.22, x0);
        let tone = 0.5 + 0.48 * v;
        let color = rgb(pal.rgb(tone));
        c.bar(x0, y0, right.min(w + bar), y0 + tall, bar / 2.0, fade * (0.55 + 0.45 * v), |_| color);
    }
}

/// Band level to bar height. The bands are decibels mapped onto 0..1, where a
/// speaking voice lives between about 0.3 and 0.8; stretch that to the full
/// height so normal speech fills the view and room noise stays flat.
fn shape(band: f32) -> f32 {
    ((band - 0.2) / 0.56).clamp(0.0, 1.0).powf(1.2)
}

/// The spectrum as mirrored rounded bars, low notes on the left.
fn bars(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let bar = (4.0 * scale).round().max(2.0);
    let pitch = bar + (2.0 * scale).round().max(1.0);
    let n = ((w + pitch - bar) / pitch).floor().max(1.0) as usize;
    let left = (w - (n as f32 * pitch - (pitch - bar))) / 2.0;
    for i in 0..n {
        // The top few bands are nearly always empty for speech, stop short.
        let at = i as f32 / n as f32 * (BANDS as f32 * 0.86);
        let (lo, f) = (at as usize, at.fract());
        let pick = |v: &[f32]| v[lo.min(BANDS - 1)] * (1.0 - f) + v[(lo + 1).min(BANDS - 1)] * f;
        let v = shape(pick(&s.bands));
        let peak = shape(pick(&s.peaks));
        let x0 = left + i as f32 * pitch;
        let tall = (bar + v * (h - bar)).min(h);
        let y0 = (h - tall) / 2.0;
        let top = rgb(pal.rgb(0.55 + 0.45 * v));
        let mid = rgb(pal.rgb(0.42 + 0.3 * v));
        c.bar(x0, y0, x0 + bar, y0 + tall, bar / 2.0, 0.6 + 0.4 * v, |t| {
            // Brightest at both ends, calmer through the middle.
            let k = (t * 2.0 - 1.0).abs();
            [mid[0] + (top[0] - mid[0]) * k, mid[1] + (top[1] - mid[1]) * k, mid[2] + (top[2] - mid[2]) * k]
        });
        // Peak caps: a dot that hangs where the bar just was.
        if peak > v + 0.06 {
            let reach = (bar + peak * (h - bar)).min(h) / 2.0;
            let dot = rgb(pal.rgb(0.95));
            for sign in [-1.0f32, 1.0] {
                let cy = h / 2.0 + sign * (reach - bar / 2.0);
                c.bar(x0, cy - bar / 2.0, x0 + bar, cy + bar / 2.0, bar / 2.0, 0.5, |_| dot);
            }
        }
    }
}

/// Three soft ribbons breathing with the low, middle and high of your voice.
fn aura(c: &mut Canvas, s: &Signal, pal: &Palette, _scale: f32) {
    let (w, h) = (c.w, c.h as f32);
    let third = BANDS / 3;
    let energy = |k: usize| {
        let part = &s.bands[k * third..(k + 1) * third];
        part.iter().sum::<f32>() / third as f32
    };
    let layers = [
        (energy(0), 1.1f32, 0.9f32, 0.45f32),
        (energy(1), 1.7, -1.3, 0.68),
        (energy(2), 2.6, 1.9, 0.92),
    ];
    for (k, (e, freq, speed, tone)) in layers.into_iter().enumerate() {
        let amp = (0.16 + 0.8 * s.level_soft + 1.1 * shape(e + 0.2)).min(1.0) * h * 0.5;
        let color = rgb(pal.rgb(tone));
        let phase = s.t * speed + k as f32 * 2.1;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            // Pinched at both ends so the ribbons live inside the capsule.
            let taper = (std::f32::consts::PI * u).sin().powf(1.3);
            let ripple = (u * freq * std::f32::consts::TAU + phase).sin() * 0.5
                + (u * freq * 2.3 * std::f32::consts::TAU - phase * 1.4).sin() * 0.22;
            let reach = (0.5 + 0.7 * ripple.abs()) * amp * taper;
            if reach <= 0.2 {
                continue;
            }
            let (y0, y1) = (h / 2.0 - reach, h / 2.0 + reach);
            for y in y0.floor().max(0.0) as usize..(y1.ceil().min(h)) as usize {
                let py = y as f32 + 0.5;
                // Soft across its whole width, densest on the centre line.
                let d = ((py - h / 2.0).abs() / reach).min(1.0);
                c.glow(x, y, color, (1.0 - d * d) * 0.42);
            }
        }
    }
}

/// The waveform itself, held still by a trigger, with a glow around the line.
fn scope(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w, c.h as f32);
    if s.wave.len() < 64 {
        return;
    }
    let start = dsp::trigger_offset(&s.wave);
    let span = (s.wave.len() - start).min(s.wave.len() / 2).max(2);
    // Normalise to the voice: a whisper and a shout both fill the height.
    let gain = 0.85 / (s.level_soft * s.level_soft * 1.4).max(0.02);
    let at = |x: usize| {
        let pos = x as f32 / w as f32 * (span - 1) as f32;
        let (i, f) = (start + pos as usize, pos.fract());
        let a = s.wave[i.min(s.wave.len() - 1)];
        let b = s.wave[(i + 1).min(s.wave.len() - 1)];
        let v = ((a + (b - a) * f) * gain).clamp(-1.0, 1.0);
        let taper = (std::f32::consts::PI * (x as f32 + 0.5) / w as f32).sin().powf(0.6);
        h / 2.0 - v * taper * (h / 2.0 - 2.0 * scale)
    };
    let core = rgb(pal.rgb(0.93));
    let halo = rgb(pal.rgb(0.62));
    let thick = 0.9 * scale;
    let reach = 5.0 * scale;
    let mut prev = at(0);
    for x in 0..w {
        let next = at(x + 1);
        let (lo, hi) = (prev.min(next), prev.max(next));
        let ya = (lo - reach).floor().max(0.0) as usize;
        let yb = (hi + reach).ceil().min(h) as usize;
        for y in ya..yb {
            let py = y as f32 + 0.5;
            // Distance to the vertical extent of this column's line segment.
            let d = if py < lo { lo - py } else if py > hi { py - hi } else { 0.0 };
            c.glow(x, y, halo, (-(d / reach) * (d / reach) * 3.0).exp() * 0.22);
            c.over(x, y, core, (thick + 0.5 - d).clamp(0.0, 1.0));
        }
        prev = next;
    }
}

/// The spectrogram: time runs left to right, pitch bottom to top. wrat's first
/// view, and the reason the terminal one exists.
fn waterfall(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w, c.h);
    let step = (2.0 * scale).max(1.0);
    let used = (BANDS as f32 * 0.9) as usize;
    for x in 0..w {
        let back = ((w - 1 - x) as f32 / step) as usize;
        let Some(col) = s.water.len().checked_sub(back + 1).and_then(|i| s.water.get(i)) else {
            continue;
        };
        let fade = smooth(0.0, w as f32 * 0.15, x as f32);
        for y in 0..h {
            let at = (1.0 - (y as f32 + 0.5) / h as f32) * (used - 1) as f32;
            let (lo, f) = (at as usize, at.fract());
            let v = col[lo] * (1.0 - f) + col[(lo + 1).min(BANDS - 1)] * f;
            if v > 0.06 {
                c.over(x, y, rgb(pal.rgb(0.2 + 0.8 * v)), smooth(0.06, 0.55, v) * fade);
            }
        }
    }
}

/// An LED matrix, in honour of the terminal wrat came from: square cells, hard
/// edges, nothing antialiased on purpose.
fn pixel(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let cell = (4.0 * scale).round().max(2.0);
    let gap = scale.round().max(1.0);
    let pitch = cell + gap;
    let cols = ((w + gap) / pitch).floor().max(1.0) as usize;
    let rows = ((h + gap) / pitch).floor().max(1.0) as usize;
    let left = ((w - (cols as f32 * pitch - gap)) / 2.0).round();
    let top = ((h - (rows as f32 * pitch - gap)) / 2.0).round();
    for i in 0..cols {
        let at = i as f32 / cols as f32 * (BANDS as f32 * 0.86);
        let v = shape(s.bands[(at as usize).min(BANDS - 1)]);
        let peak = shape(s.peaks[(at as usize).min(BANDS - 1)]);
        let lit = (v * rows as f32).round() as usize;
        let cap = ((peak * rows as f32).round() as usize).min(rows);
        for r in 0..rows {
            // Row 0 is the bottom one.
            let x0 = left + i as f32 * pitch;
            let y0 = top + (rows - 1 - r) as f32 * pitch;
            let (color, a) = if r < lit {
                (rgb(pal.rgb(0.45 + 0.5 * r as f32 / rows as f32)), 1.0)
            } else if cap > lit && r + 1 == cap {
                (rgb(pal.rgb(0.95)), 0.85)
            } else {
                ([1.0, 1.0, 1.0], 0.055)
            };
            for y in y0 as usize..((y0 + cell) as usize).min(c.h) {
                for x in x0 as usize..((x0 + cell) as usize).min(c.w) {
                    c.over(x, y, color, a);
                }
            }
        }
    }
}

/// Recent spectra as stacked lines receding into the distance, the newest in
/// front, each one hiding whatever is behind it: the pulsar plot from the
/// record sleeve, drawn from your voice.
fn ridge(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w, c.h as f32);
    let lut = Lut::new(pal);
    let rows = ((h / (5.5 * scale)) as usize).clamp(5, RIDGE_KEEP - 4);
    // The farthest row is drawn this much smaller than the front one.
    let small = 0.44f32;
    let (front, back) = (h - 2.0 * scale, h * 0.3);
    let used = BANDS as f32 * 0.86 - 1.0;
    let half = 0.7 * scale;
    // The top of everything drawn so far, per column. Rows go front to back
    // and each only draws above it, which is the hidden-line part.
    let mut horizon = vec![h; w];
    let mut line = [0.0f32; BANDS];
    for i in 0..=rows {
        // The front row is live; behind it the snapshots slide back smoothly.
        let z = if i == 0 { 0.0 } else { (i - 1) as f32 + s.ridge_phase.clamp(0.0, 1.0) };
        let depth = (z / rows as f32).min(1.0);
        let size = 1.0 / (1.0 + (1.0 / small - 1.0) * depth);
        let near = (size - small) / (1.0 - small);
        let base = back + (front - back) * near;
        let amp = h * 0.36 * size;
        let fade = 1.0 - smooth(0.45, 1.0, depth);
        if fade <= 0.0 {
            break;
        }
        let data = if i == 0 { Some(&s.bands) } else { s.ridge.len().checked_sub(i).and_then(|k| s.ridge.get(k)) };
        for (k, v) in line.iter_mut().enumerate() {
            *v = data.and_then(|d| d.get(k)).map_or(0.0, |b| shape(*b));
        }
        let inset = w as f32 * 0.2 * (1.0 - near);
        let (xl, span) = (inset, (w as f32 - 2.0 * inset).max(1.0));
        let height = |x: f32| {
            let u = ((x - xl) / span).clamp(0.0, 1.0);
            // Flat at both ends, as on the sleeve.
            let taper = smooth(0.0, 0.14, u) * smooth(1.0, 0.86, u);
            (curve(&line, u * used).clamp(0.0, 1.0) * taper, taper)
        };
        let xa = xl.floor().max(0.0) as usize;
        let xb = ((xl + span).ceil() as usize).min(w);
        let depth_glow = (amp * 0.7).max(5.0 * scale);
        let mut prev = base - amp * height(xa as f32).0;
        for x in xa..xb {
            let (v, taper) = height(x as f32 + 1.0);
            let next = base - amp * v;
            let (lo, hi) = (prev.min(next), prev.max(next));
            prev = next;
            let (top, floor) = (lo - half, horizon[x]);
            if top >= floor {
                continue;
            }
            horizon[x] = top;
            let ink = lut.at(0.4 + 0.3 * near + 0.35 * v);
            let fill = lut.at(0.22 + 0.2 * near + 0.2 * v);
            let ink_a = fade * (0.34 + 0.66 * v.sqrt()) * (0.25 + 0.75 * taper);
            let fill_a = fade * (0.1 + 0.4 * v);
            for y in top.floor().max(0.0) as usize..(floor.ceil().max(0.0) as usize).min(c.h) {
                let fy = y as f32;
                // The share of this pixel between the line's top and the horizon.
                let cover = (fy + 1.0 - top).clamp(0.0, 1.0) + (floor - fy).clamp(0.0, 1.0) - 1.0;
                if cover <= 0.0 {
                    continue;
                }
                let under = fy + 0.5 - hi;
                let stroke = (half + 0.5 - under).clamp(0.0, 1.0);
                let glow = (1.0 - under / depth_glow).max(0.0);
                let (ka, kb) = (stroke * ink_a * cover, (1.0 - stroke) * fill_a * glow * glow * cover);
                let p = &mut c.px[y * w + x];
                *p = [p[0] + ink[0] * ka + fill[0] * kb, p[1] + ink[1] * ka + fill[1] * kb, p[2] + ink[2] * ka + fill[2] * kb, p[3] + ka + kb];
            }
        }
    }
}

/// The waveform wrapped around a circle that spins faster the louder you
/// are, trailing fading ghosts of itself. On a wide canvas the ghosts drift
/// out to both sides instead of sinking into the middle.
fn rings(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let lut = Lut::new(pal);
    let mid = [w / 2.0, h / 2.0];
    let fit = (w.min(h) / 2.0 - 2.0 * scale).max(1.0);
    let radius = fit * (0.56 + 0.1 * s.level);
    let swing = fit * (0.07 + 0.2 * s.level);
    let room = (w / 2.0 - fit).max(0.0);
    let apart = smooth(fit, fit * 2.0, room) * (room / (GHOSTS as f32 + 0.4)).min(fit * 1.5);

    c.spot(mid, 0.0, fit * (0.14 + 0.3 * s.level), lut.at(0.55 + 0.4 * s.level), 0.0, 0.1 + 0.5 * s.level);

    let mut ring = |wave: &[f32], at: [f32; 2], size: f32, turn: f32, half: f32, reach: f32, alpha: [f32; 2], tone: f32| {
        let n = wave.len();
        if n < 3 {
            return;
        }
        let point = |i: usize| {
            let v = wave[i % n];
            let (sin, cos) = (i as f32 / n as f32 * TAU + turn).sin_cos();
            let r = (radius + swing * v) * size;
            ([at[0] + cos * r, at[1] + sin * r], lut.at(tone + 0.3 * v.abs()))
        };
        let mut prev = point(0);
        for i in 1..=n {
            let next = point(i);
            // A small ring has more points than pixels; skip the crowded ones.
            if i < n && far(prev.0, next.0) < 1.5 * scale {
                continue;
            }
            c.stroke(prev.0, next.0, half, reach, alpha, prev.1, next.1);
            prev = next;
        }
    };

    for (k, ghost) in s.ring_ghosts.iter().rev().enumerate() {
        // Ghosts age smoothly: each one shrinks, falls behind and fades until
        // the next one is born on top of the live ring.
        let age = k as f32 + s.ghost_phase.clamp(0.0, 1.0);
        let left = (1.0 - age / GHOSTS as f32).max(0.0);
        if left <= 0.0 {
            continue;
        }
        let size = 1.0 - 0.1 * age;
        let turn = s.spin - age * (0.1 + 0.35 * s.level_soft);
        let alpha = [0.6 * left, 0.14 * left];
        let half = (0.3 + 0.5 * left) * scale;
        for side in [-1.0f32, 1.0] {
            ring(ghost, [mid[0] + side * age * apart, mid[1]], size, turn, half, half + 2.0 * scale, alpha, 0.3 + 0.3 * left);
            if apart <= 0.0 {
                break;
            }
        }
    }
    ring(&s.ring, mid, 1.0, s.spin, 0.9 * scale, 6.0 * scale, [0.96, 0.3], 0.66 + 0.1 * s.level);
}

/// The signal drawn against itself a moment later, which turns a voice into a
/// slowly turning knot of loops: a vectorscope for one microphone.
fn lissa(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let lut = Lut::new(pal);
    let mid = [w / 2.0, h / 2.0];
    // A wide canvas stretches the figure sideways, up to a point.
    let ry = (h / 2.0 - 3.0 * scale).max(1.0);
    let rx = (w / 2.0 - 3.0 * scale).clamp(1.0, ry * 5.0);
    let size = 0.6 + 0.38 * s.level;
    let (sin, cos) = s.twirl.sin_cos();
    let n = s.lissa.len();
    let point = |i: usize| {
        let [x, y] = s.lissa[i];
        let at = [mid[0] + (x * cos - y * sin) * rx * size, mid[1] + (x * sin + y * cos) * ry * size];
        (at, lut.at(0.45 + 0.52 * i as f32 / n as f32))
    };
    c.spot(mid, 0.0, ry * (0.2 + 0.5 * s.level), lut.at(0.5), 0.0, 0.08 + 0.2 * s.level);
    if n < 2 {
        return;
    }
    let mut prev = point(0);
    for i in 1..n {
        let next = point(i);
        if i + 1 < n && far(prev.0, next.0) < 1.5 * scale {
            continue;
        }
        // The trace has two loose ends; let them trail off.
        let u = i as f32 / n as f32;
        let ends = smooth(0.0, 0.2, u) * smooth(1.0, 0.94, u);
        c.stroke(prev.0, next.0, (0.4 + 0.5 * ends) * scale, 5.5 * scale, [0.95 * ends, 0.26 * ends], prev.1, next.1);
        prev = next;
    }
}

/// A cloud of particles circling the middle, each on its own orbit. Your
/// voice throws them outward and they swirl back; fast ones burn hotter.
fn swarm(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let lut = Lut::new(pal);
    let pad = 4.0 * scale;
    // The disc the particles live in becomes an ellipse on a wide canvas.
    let ry = (h / 2.0 - pad).max(1.0);
    let rx = (w / 2.0 - pad).clamp(1.0, ry * 6.0);
    let n = crowd(c, scale, 350.0, MOTES).min(s.swarm.len());
    for (i, m) in s.swarm.iter().take(n).enumerate() {
        let at = [w / 2.0 + m.x * rx, h / 2.0 + m.y * ry];
        let big = 0.55 + 1.3 * cell_noise(i as u16, 141, 1).powi(2);
        let r = big * scale * (0.8 + 0.5 * m.heat);
        let color = lut.at(0.42 + 0.24 * cell_noise(i as u16, 143, 1) + 0.33 * m.heat);
        // Where it was a moment ago: a tail that grows with speed.
        let tail = [at[0] - m.vx * rx * 0.1, at[1] - m.vy * ry * 0.1];
        c.streak(tail, at, r, color, 0.5);
        c.spot(at, r, r * 3.5 + 2.0 * scale, color, 0.55 + 0.4 * m.heat, 0.1 + 0.2 * m.heat);
    }
}

/// A slow field of colour, four waves crossing. Louder speech stirs it
/// faster and lights it up, but through `level_slow`, so it swells with a
/// sentence rather than flashing with each syllable.
fn plasma(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let unit = w.min(h);
    let lift = (0.55 + 0.55 * s.level_slow).min(1.0);
    // Dark parts of the field are also the clear ones, so what shows on the
    // panel behind is drifting light rather than a tinted sheet.
    let mut table = [[0.0f32; 4]; 256];
    for (i, e) in table.iter_mut().enumerate() {
        let heat = i as f32 / 255.0;
        let color = rgb(pal.rgb(0.14 + 0.84 * heat));
        let a = 0.08 + 0.75 * smooth(0.0, 1.0, heat);
        *e = [color[0] * a, color[1] * a, color[2] * a, a];
    }
    let (p, k) = (s.swirl, 1.0 / unit);
    let (mx, my) = ((unit * 0.28).max(w * 0.1), unit * 0.28);
    wash(
        c,
        ((8.0 * scale) as usize).max(4),
        |x, y| {
            let (u, v) = (x * k, y * k);
            let (dx, dy) = ((x - w / 2.0) * k, (y - h / 2.0) * k);
            let sum = (u * 6.5 + p).sin()
                + (v * 5.6 - p * 0.8).sin()
                + ((u + v) * 4.0 + p * 1.4).sin()
                + ((dx * dx + dy * dy).sqrt() * 9.0 - p * 2.6).sin();
            let edge = smooth(0.0, mx, x.min(w - x)) * smooth(0.0, my, y.min(h - y));
            [smooth(0.18, 0.82, sum * 0.125 + 0.5) * lift, edge]
        },
        |v| {
            let e = table[((v[0] * 255.0) as usize).min(255)];
            [e[0] * v[1], e[1] * v[1], e[2] * v[1], e[3] * v[1]]
        },
    );
}

/// Flying into a field of stars. They drift in silence and streak past when
/// you speak, the louder the faster.
fn warp(c: &mut Canvas, s: &Signal, pal: &Palette, scale: f32) {
    let (w, h) = (c.w as f32, c.h as f32);
    let lut = Lut::new(pal);
    let mid = [w / 2.0, h / 2.0];
    // What you are flying toward.
    c.spot(mid, 0.0, w.min(h) * (0.1 + 0.25 * s.level_soft), lut.at(0.6), 0.0, 0.06 + 0.3 * s.level_soft);
    let n = crowd(c, scale, 140.0, STARS).min(s.stars.len());
    let cruise = s.cruise();
    let pad = 4.0 * scale;
    for (i, star) in s.stars.iter().take(n).enumerate() {
        let [x, y, z] = *star;
        if !(z > 0.0) {
            continue;
        }
        // The same star a fraction of a second ago, further away: the streak.
        let then = z + cruise * star_pace(i) * 0.16 + 0.003;
        let head = [mid[0] + x / z * w * 0.25, mid[1] + y / z * h * 0.25];
        let tail = [mid[0] + x / then * w * 0.25, mid[1] + y / then * h * 0.25];
        if tail[0] < -pad || tail[0] > w + pad || tail[1] < -pad || tail[1] > h + pad {
            continue;
        }
        let near = (1.0 - z).clamp(0.0, 1.0);
        let r = (0.5 + 1.7 * near * near) * scale;
        // Stars fade in from the distance instead of popping into being.
        let alpha = smooth(1.0, 0.8, z) * (0.5 + 0.5 * near);
        c.streak(tail, head, r, lut.at(0.45 + 0.55 * near), alpha);
    }
}

/// A stand-in voice for previews and headless snapshots: voiced syllables with
/// pauses, so every view has something real to draw without a microphone.
pub fn demo_voice(buf: &mut VecDeque<f32>, from: f32, seconds: f32, rate: u32) -> f32 {
    let n = (seconds * rate as f32) as usize;
    let mut peak = 0.0f32;
    for i in 0..n {
        let t = from + i as f32 / rate as f32;
        let syllable = ((t * 5.1).sin() * 0.5 + 0.5).powi(2);
        let phrase = if (t % 5.0) < 3.6 { 1.0 } else { 0.03 };
        let pitch = 140.0 + 30.0 * (t * 0.7).sin();
        let voice: f32 = (1..9)
            .map(|k| (std::f32::consts::TAU * pitch * k as f32 * t).sin() / (k as f32).powf(0.8))
            .sum();
        let hiss = (wrat_core::noise::cell_noise((i % 65_000) as u16, 7, (t * 50.0) as u32) - 0.5) * 0.25 * syllable;
        let v = (voice * 0.16 + hiss) * syllable * phrase;
        peak = peak.max(v.abs());
        if buf.len() >= wrat_core::audio::VIZ_SAMPLES {
            buf.pop_front();
        }
        buf.push_back(v);
    }
    peak.min(1.0)
}

/// A `Signal` that has been listening to the demo voice for `seconds`.
pub fn demo_signal(seconds: f32) -> Signal {
    let rate = 16_000;
    let mut s = Signal::new(rate);
    let mut buf = VecDeque::new();
    let dt = 1.0 / 60.0;
    let mut t = 0.0;
    while t < seconds {
        let peak = demo_voice(&mut buf, t, dt, rate);
        s.feed(&buf, peak, dt);
        t += dt;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> &'static Palette {
        wrat_core::palette::by_name("magma")
    }

    fn silent(seconds: f32) -> Signal {
        let mut s = Signal::new(16_000);
        let quiet: VecDeque<f32> = std::iter::repeat_n(0.0, 4096).collect();
        for _ in 0..(seconds * 60.0) as usize {
            s.feed(&quiet, 0.0, 1.0 / 60.0);
        }
        s
    }

    /// The median time of one frame, in milliseconds.
    fn frame_ms(frames: usize, mut draw: impl FnMut() -> Vec<u8>) -> f64 {
        std::hint::black_box(draw());
        let mut took: Vec<f64> = (0..frames)
            .map(|_| {
                let started = std::time::Instant::now();
                std::hint::black_box(draw());
                started.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        took.sort_by(f64::total_cmp);
        took[took.len() / 2]
    }

    #[test]
    fn there_are_twelve_views_and_four_celebrations() {
        let ids: Vec<&str> = VIEWS.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["wave", "bars", "aura", "scope", "waterfall", "pixel", "ridge", "rings", "lissa", "swarm", "plasma", "warp"]);
        let fx: Vec<&str> = DONE_FX.iter().map(|(id, _)| *id).collect();
        assert_eq!(fx, ["rings", "bloom", "ripple", "spiral"]);
        // Every id is really drawn by its own view, not by the fallback.
        let s = demo_signal(1.0);
        for id in &ids[1..] {
            assert_ne!(render(id, &s, palette(), 120, 90, 1.0), render("wave", &s, palette(), 120, 90, 1.0), "{id}");
        }
    }

    #[test]
    fn every_view_draws_something_and_stays_in_bounds() {
        let s = demo_signal(2.6);
        for (id, _) in VIEWS {
            for (w, h, scale) in [
                (340usize, 56usize, 2.0f32),
                (520, 80, 2.0),
                (97, 23, 1.0),
                (1, 1, 1.0),
                (1400, 300, 2.0),
                (240, 180, 1.0),
                (960, 720, 2.0),
                (300, 700, 2.0),
            ] {
                let rgba = render(id, &s, palette(), w, h, scale);
                assert_eq!(rgba.len(), w * h * 4, "{id} at {w}x{h}");
                if w > 90 {
                    let lit = rgba.chunks_exact(4).filter(|p| p[3] > 24).count();
                    assert!(lit > w * h / 200, "{id} at {w}x{h} drew almost nothing ({lit} px)");
                }
            }
        }
    }

    #[test]
    fn a_signal_that_was_never_fed_still_draws() {
        let s = Signal::new(16_000);
        for (id, _) in VIEWS {
            for (w, h) in [(1usize, 1usize), (2, 1), (1, 7), (340, 56), (480, 360)] {
                assert_eq!(render(id, &s, palette(), w, h, 2.0).len(), w * h * 4, "{id} at {w}x{h}");
            }
        }
    }

    #[test]
    fn silence_is_calm() {
        // No signal: views must not flash, fill the area or draw noise.
        let s = silent(2.0);
        for (id, _) in VIEWS {
            for (w, h) in [(340usize, 56usize), (480, 360)] {
                let rgba = render(id, &s, palette(), w, h, 2.0);
                let bright = rgba.chunks_exact(4).filter(|p| p[3] > 128).count();
                assert!(bright < w * h / 6, "{id} is loud in silence at {w}x{h} ({bright} px)");
            }
        }
    }

    #[test]
    fn an_unknown_view_falls_back_to_wave() {
        let s = demo_signal(1.0);
        assert_eq!(render("nope", &s, palette(), 120, 30, 1.0), render("wave", &s, palette(), 120, 30, 1.0));
    }

    #[test]
    fn the_same_feeds_draw_the_same_frame() {
        let (a, b) = (demo_signal(1.7), demo_signal(1.7));
        for (id, _) in VIEWS {
            assert_eq!(render(id, &a, palette(), 200, 120, 2.0), render(id, &b, palette(), 200, 120, 2.0), "{id}");
        }
    }

    #[test]
    fn a_capsule_frame_is_cheap() {
        // The budget is a 60 Hz frame; a capsule frame should be a rounding
        // error inside it even in a debug build.
        let s = demo_signal(2.0);
        for (id, _) in VIEWS {
            let ms = frame_ms(15, || render(id, &s, palette(), 520, 80, 2.0));
            assert!(ms < 1.0, "a capsule frame of {id} took {ms:.2} ms");
        }
    }

    #[test]
    fn a_stage_frame_fits_the_budget() {
        // The stage window is far bigger than a capsule and still has to
        // leave most of a 60 Hz frame to everything else.
        let s = demo_signal(2.0);
        for (id, _) in VIEWS {
            let ms = frame_ms(9, || render(id, &s, palette(), 960, 720, 2.0));
            assert!(ms < 6.0, "a stage frame of {id} took {ms:.2} ms");
        }
    }

    #[test]
    fn the_swarm_neither_collapses_nor_leaks() {
        let mut s = Signal::new(16_000);
        let mut buf = VecDeque::new();
        let dt = 1.0 / 60.0;
        for frame in 0..3600 {
            let peak = demo_voice(&mut buf, frame as f32 * dt, dt, 16_000);
            s.feed(&buf, peak, dt);
            if frame % 300 != 299 {
                continue;
            }
            let n = s.swarm.len() as f32;
            assert!(s.swarm.iter().all(|m| m.x.is_finite() && m.y.is_finite() && m.vx.is_finite() && m.vy.is_finite()));
            let radii: Vec<f32> = s.swarm.iter().map(|m| (m.x * m.x + m.y * m.y).sqrt()).collect();
            assert!(radii.iter().all(|r| *r <= 1.001), "a particle left the disc at frame {frame}");
            // Not pressed against the wall either: that would be a ring.
            let rim = radii.iter().filter(|r| **r > 0.97).count();
            assert!(rim < s.swarm.len() / 8, "{rim} particles on the rim at frame {frame}");
            let mean = radii.iter().sum::<f32>() / n;
            let spread = (radii.iter().map(|r| (r - mean) * (r - mean)).sum::<f32>() / n).sqrt();
            assert!(spread > 0.08, "the swarm collapsed into a ring at frame {frame} (spread {spread:.3})");
            // And still all the way round the middle, not bunched on one side.
            let (cx, cy) = (s.swarm.iter().map(|m| m.x).sum::<f32>() / n, s.swarm.iter().map(|m| m.y).sum::<f32>() / n);
            assert!(cx.abs() < 0.2 && cy.abs() < 0.2, "the swarm drifted off to ({cx:.2}, {cy:.2}) at frame {frame}");
            assert!(mean > 0.2 && mean < 0.8, "mean radius {mean:.2} at frame {frame}");
        }
    }

    #[test]
    fn a_stalled_frame_does_not_break_the_state() {
        let mut s = demo_signal(1.0);
        let buf: VecDeque<f32> = std::iter::repeat_n(0.3, 4096).collect();
        for dt in [30.0, 0.0, -1.0, f32::NAN, 1.0 / 60.0] {
            s.feed(&buf, 0.9, dt);
        }
        assert!(s.swarm.iter().all(|m| m.x.is_finite() && m.y.is_finite() && m.x.abs() <= 1.001 && m.y.abs() <= 1.001));
        assert!(s.stars.iter().all(|p| p[2] > 0.0 && p[2] <= 1.0));
        assert!(s.ridge.len() <= RIDGE_KEEP && s.ring_ghosts.len() <= GHOSTS);
        assert!(s.spin.is_finite() && s.twirl.is_finite() && s.swirl.is_finite());
    }

    #[test]
    fn the_celebration_opens_and_is_gone_by_the_end() {
        for (fx, _) in DONE_FX {
            for (w, h) in [(340usize, 56usize), (480, 360), (1, 1)] {
                let end = render_done(fx, 1.0, 7, palette(), w, h, 2.0);
                assert_eq!(end.len(), w * h * 4);
                assert!(end.iter().all(|b| *b == 0), "{fx} leaves something behind at {w}x{h}");
                let mid = render_done(fx, 0.3, 7, palette(), w, h, 2.0);
                if w > 1 {
                    let lit = mid.chunks_exact(4).filter(|p| p[3] > 24).count();
                    assert!(lit > w * h / 100, "{fx} drew almost nothing at {w}x{h} ({lit} px)");
                    // It is laid over a view: it must not hide all of it.
                    let solid = mid.chunks_exact(4).filter(|p| p[3] > 250).count();
                    assert!(solid < w * h / 2, "{fx} is a solid fill at {w}x{h}");
                }
                assert_eq!(mid, render_done(fx, 0.3, 7, palette(), w, h, 2.0), "{fx} is not repeatable");
            }
            // It starts in the middle: early on the corners are still clear.
            let early = render_done(fx, 0.08, 7, palette(), 480, 360, 2.0);
            assert_eq!(early[3], 0, "{fx} starts at the corner");
            // The middle third, not the very centre: a ring is hollow there.
            let middle = (120..240).flat_map(|y| (160..320).map(move |x| (y * 480 + x) * 4 + 3)).filter(|i| early[*i] > 24).count();
            assert!(middle > 200, "{fx} does not start in the middle ({middle} px)");
            assert_ne!(render_done(fx, 0.3, 7, palette(), 200, 150, 2.0), render_done(fx, 0.3, 8, palette(), 200, 150, 2.0), "{fx} ignores its seed");
            assert!(render_done(fx, f32::NAN, 7, palette(), 40, 30, 2.0).iter().all(|b| *b == 0));
        }
        assert_eq!(render_done("nope", 0.4, 3, palette(), 120, 90, 2.0), render_done("rings", 0.4, 3, palette(), 120, 90, 2.0));
    }

    /// An image as a PNG, stored without compression: enough to look at.
    fn png(w: usize, h: usize, rgb: &[u8]) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &b in bytes {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            !crc
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            out.extend_from_slice(&body);
            out.extend_from_slice(&crc(&body).to_be_bytes());
        }
        let mut raw = Vec::with_capacity((w * 3 + 1) * h);
        for row in rgb.chunks_exact(w * 3) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut zlib = vec![0x78, 0x01];
        let blocks = raw.chunks(65_535).count();
        for (i, block) in raw.chunks(65_535).enumerate() {
            zlib.push((i + 1 == blocks) as u8);
            zlib.extend_from_slice(&(block.len() as u16).to_le_bytes());
            zlib.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in &raw {
            a = (a + byte as u32) % 65_521;
            b = (b + a) % 65_521;
        }
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut head = Vec::new();
        head.extend_from_slice(&(w as u32).to_be_bytes());
        head.extend_from_slice(&(h as u32).to_be_bytes());
        head.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &head);
        chunk(&mut out, b"IDAT", &zlib);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    /// A dark sheet that tiles are laid onto, as the panel behind a view is.
    struct Sheet {
        w: usize,
        h: usize,
        rgb: Vec<u8>,
    }

    impl Sheet {
        fn new(w: usize, h: usize) -> Sheet {
            Sheet { w, h, rgb: [20u8, 20, 26].repeat(w * h) }
        }

        fn paste(&mut self, x0: usize, y0: usize, w: usize, rgba: &[u8]) {
            for (i, p) in rgba.chunks_exact(4).enumerate() {
                let at = ((y0 + i / w) * self.w + x0 + i % w) * 3;
                let a = p[3] as f32 / 255.0;
                for k in 0..3 {
                    self.rgb[at + k] = (p[k] as f32 * a + self.rgb[at + k] as f32 * (1.0 - a) + 0.5) as u8;
                }
            }
        }

        fn save(&self, path: &std::path::Path) {
            std::fs::write(path, png(self.w, self.h, &self.rgb)).expect("write the sheet");
        }
    }

    /// Every view on one sheet, to look at. Run with
    /// `WRAT_SHEET=/tmp/viz-sheet.png cargo test contact_sheet -- --ignored`.
    /// The stage tiles come first, four to a row in `VIEWS` order, then the
    /// two capsule sizes, three to a row; `viz-done.png` beside it has one row
    /// per celebration at progress 0.15, 0.4, 0.65 and 0.85, each drawn over
    /// a stage view and then, on the right, over a capsule.
    #[test]
    #[ignore]
    fn contact_sheet() {
        let Some(path) = std::env::var_os("WRAT_SHEET").map(std::path::PathBuf::from) else {
            return;
        };
        let pal = wrat_core::palette::by_name(&std::env::var("WRAT_SHEET_THEME").unwrap_or_default());
        let s = match std::env::var("WRAT_SHEET_SILENT") {
            Ok(_) => silent(2.6),
            Err(_) => demo_signal(std::env::var("WRAT_SHEET_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(2.6)),
        };
        let gap = 12;
        let (tw, th) = (480, 360);
        let stage_rows = VIEWS.len().div_ceil(4);
        let capsule_rows = VIEWS.len().div_ceil(3);
        let mut sheet = Sheet::new(gap + 4 * (tw + gap), gap + stage_rows * (th + gap) + capsule_rows * (80 + gap + 56 + gap));
        for (i, (id, _)) in VIEWS.iter().enumerate() {
            sheet.paste(gap + (i % 4) * (tw + gap), gap + (i / 4) * (th + gap), tw, &render(id, &s, pal, tw, th, 2.0));
        }
        let top = gap + stage_rows * (th + gap);
        for (i, (id, _)) in VIEWS.iter().enumerate() {
            sheet.paste(gap + (i % 3) * (520 + gap), top + (i / 3) * (80 + gap), 520, &render(id, &s, pal, 520, 80, 2.0));
        }
        let top = top + capsule_rows * (80 + gap);
        for (i, (id, _)) in VIEWS.iter().enumerate() {
            sheet.paste(gap + (i % 3) * (520 + gap), top + (i / 3) * (56 + gap), 340, &render(id, &s, pal, 340, 56, 2.0));
        }
        sheet.save(&path);

        let steps = [0.15, 0.4, 0.65, 0.85];
        let mut done = Sheet::new(gap + 4 * (tw + gap) + 520 + gap, gap + DONE_FX.len() * (th + gap));
        for (row, (fx, _)) in DONE_FX.iter().enumerate() {
            let y = gap + row * (th + gap);
            for (i, p) in steps.into_iter().enumerate() {
                let seed = 11 + row as u32 * 5 + i as u32;
                let x = gap + i * (tw + gap);
                done.paste(x, y, tw, &render("bars", &s, pal, tw, th, 2.0));
                done.paste(x, y, tw, &render_done(fx, p, seed, pal, tw, th, 2.0));
                let (x, y) = (gap + 4 * (tw + gap), y + i * (80 + gap));
                done.paste(x, y, 520, &render("wave", &s, pal, 520, 80, 2.0));
                done.paste(x, y, 520, &render_done(fx, p, seed, pal, 520, 80, 2.0));
            }
        }
        done.save(&path.with_file_name("viz-done.png"));
    }

    /// Prints what each view and celebration costs. Run with
    /// `cargo test frame_times -- --ignored --nocapture --test-threads 1`.
    #[test]
    #[ignore]
    fn frame_times() {
        let s = demo_signal(2.0);
        for (id, _) in VIEWS {
            let stage = frame_ms(31, || render(id, &s, palette(), 960, 720, 2.0));
            let capsule = frame_ms(31, || render(id, &s, palette(), 520, 80, 2.0));
            println!("{id:>10}  960x720 {stage:5.2} ms   520x80 {capsule:5.3} ms");
        }
        for (fx, _) in DONE_FX {
            let stage = frame_ms(31, || render_done(fx, 0.6, 5, palette(), 960, 720, 2.0));
            let capsule = frame_ms(31, || render_done(fx, 0.6, 5, palette(), 520, 80, 2.0));
            println!("done {fx:>6}  960x720 {stage:5.2} ms   520x80 {capsule:5.3} ms");
        }
        let mut live = demo_signal(2.0);
        let mut buf = VecDeque::new();
        let mut t = 2.0;
        let feed = frame_ms(301, || {
            let peak = demo_voice(&mut buf, t, 1.0 / 60.0, 16_000);
            t += 1.0 / 60.0;
            let started = std::time::Instant::now();
            live.feed(&buf, peak, 1.0 / 60.0);
            std::hint::black_box(started.elapsed());
            Vec::new()
        });
        println!("feed (with the demo voice) {feed:5.3} ms");
    }
}
