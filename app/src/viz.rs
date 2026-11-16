//! The visualizers, drawn on the CPU into an RGBA image that Rune streams to
//! the GPU. A capsule is a few tens of thousands of pixels, so this costs next
//! to nothing, and it means every view is ours down to the pixel: no terminal
//! cells, no glyph tricks, real antialiasing and real glow.
//!
//! Nothing here knows about Rune or windows. `Signal` turns audio into the
//! handful of smoothed numbers the views read, `render` turns those into
//! pixels, and both are plain functions that tests can call.

use std::collections::VecDeque;
use wrat_core::dsp::{self, Spectro};
use wrat_core::palette::Palette;

/// Every view, in the order settings cycles through them.
pub const VIEWS: [(&str, &str); 6] = [
    ("wave", "Wave"),
    ("bars", "Bars"),
    ("aura", "Aura"),
    ("scope", "Scope"),
    ("waterfall", "Waterfall"),
    ("pixel", "Pixel"),
];

const BANDS: usize = 48;
/// One envelope bar per this many seconds of sound.
const ENV_STEP: f32 = 0.07;
const ENV_KEEP: usize = 400;
const WATER_KEEP: usize = 360;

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
        }
    }

    pub fn reset(&mut self, sample_rate: u32) {
        *self = Signal::new(sample_rate);
    }

    /// Advance by `dt` seconds with the latest audio. `raw` is the peak level
    /// of the newest buffer, 0..1.
    pub fn feed(&mut self, samples: &VecDeque<f32>, raw: f32, dt: f32) {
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
        let mut out = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.001 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            for c in &p[..3] {
                out.push(((c / a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
            out.push((a * 255.0 + 0.5) as u8);
        }
        out
    }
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
        _ => wave(&mut c, s, pal, scale),
    }
    c.into_rgba()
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
/// speaking voice lives between about 0.35 and 0.8; stretch that to the full
/// height so normal speech fills the view and room noise stays flat.
fn shape(band: f32) -> f32 {
    ((band - 0.3) / 0.5).clamp(0.0, 1.0).powf(1.25)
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

    #[test]
    fn every_view_draws_something_and_stays_in_bounds() {
        let s = demo_signal(2.4);
        for (id, _) in VIEWS {
            for (w, h, scale) in [(340usize, 56usize, 2.0f32), (97, 23, 1.0), (1, 1, 1.0), (1400, 300, 2.0)] {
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
    fn silence_is_calm() {
        // No signal: views must not flash, fill the capsule or draw noise.
        let mut s = Signal::new(16_000);
        let quiet: VecDeque<f32> = std::iter::repeat_n(0.0, 4096).collect();
        for _ in 0..120 {
            s.feed(&quiet, 0.0, 1.0 / 60.0);
        }
        for (id, _) in VIEWS {
            let rgba = render(id, &s, palette(), 340, 56, 2.0);
            let bright = rgba.chunks_exact(4).filter(|p| p[3] > 128).count();
            assert!(bright < 340 * 56 / 6, "{id} is loud in silence ({bright} px)");
        }
    }

    #[test]
    fn an_unknown_view_falls_back_to_wave() {
        let s = demo_signal(1.0);
        assert_eq!(render("nope", &s, palette(), 120, 30, 1.0), render("wave", &s, palette(), 120, 30, 1.0));
    }

    #[test]
    fn a_frame_is_cheap() {
        // The budget is a 60 Hz frame; a capsule frame should be a rounding
        // error inside it even in a debug build.
        let s = demo_signal(2.0);
        let started = std::time::Instant::now();
        for (id, _) in VIEWS {
            for _ in 0..20 {
                std::hint::black_box(render(id, &s, palette(), 520, 80, 2.0));
            }
        }
        let per_frame = started.elapsed().as_secs_f64() / (VIEWS.len() * 20) as f64;
        assert!(per_frame < 0.008, "a capsule frame took {:.2} ms", per_frame * 1000.0);
    }
}
