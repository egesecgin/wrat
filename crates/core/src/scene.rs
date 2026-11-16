//! Everything one audio signal needs to be drawn: its spectrum, band history,
//! particle state and animation phases. The app owns one `Scene` per track, so
//! mic and system audio get independent graphs when recording both.

use crate::dsp::Spectro;
use std::cell::RefCell;
use std::collections::VecDeque;

/// A cached cell grid for the views that simulate on their own clock. Drawing
/// happens every frame, but these only change on `step`, and an unchanged
/// frame costs the terminal nothing: fewer redraws is the whole GPU story.
#[derive(Default)]
pub struct Grid {
    pub w: usize,
    pub h: usize,
    pub tick: u32,
    pub data: Vec<u8>,
    pub heat: Vec<f32>,
}

pub struct Scene {
    pub spectro: Spectro,
    pub scope_buf: Vec<f32>,
    /// Smoothed log-frequency bands + falling peak caps (bars/ridge food).
    pub bands: Vec<f32>,
    pub band_peaks: Vec<f32>,
    /// The same bands with heavy easing, for views that wash the whole screen
    /// and would strobe if they followed speech syllable by syllable.
    pub bands_soft: Vec<f32>,
    /// Recent band snapshots, oldest first (ridge visualizer).
    pub ridge: VecDeque<Vec<f32>>,
    /// Older waveform snapshots for the rings ghost trails.
    pub ring_ghosts: VecDeque<Vec<f32>>,
    pub level: f32,
    /// `level` eased over about a second.
    pub level_soft: f32,
    pub peak_hold: f32,
    /// Screen-space smoothed duo traces (256 columns each), kills flicker.
    pub duo_a: Vec<f32>,
    pub duo_b: Vec<f32>,
    /// Unsmoothed bands from the latest FFT column (ridge front line).
    pub bands_raw: Vec<f32>,
    /// Matrix-rain columns: (head position 0..1+, speed).
    pub rain: Vec<(f32, f32)>,
    /// Particle swarm: (x, y, vx, vy, hue) in 0..1 space.
    pub swarm: Vec<(f32, f32, f32, f32, f32)>,
    pub ridge_tick: u32,
    /// Integrated animation phases. `time * speed` looks equivalent until the
    /// speed changes: then the whole figure jumps by `time * delta`, further
    /// the longer the app has been open. Adding `speed * dt` each tick can't.
    pub spin: f32,
    pub twirl: f32,
    pub swirl: f32,
    pub flown: f32,
    pub plasma: RefCell<Grid>,
    pub fire: RefCell<Grid>,
}

/// Seconds per physics tick; the app ticks at a fixed 30 Hz whatever the
/// drawing rate is, so changing the frame rate never changes the speed.
const DT: f32 = 0.033;

impl Scene {
    pub fn new(sample_rate: u32) -> Scene {
        Scene {
            spectro: Spectro::new(sample_rate),
            scope_buf: Vec::new(),
            bands: vec![0.0; 64],
            band_peaks: vec![0.0; 64],
            bands_soft: vec![0.0; 64],
            ridge: VecDeque::new(),
            ring_ghosts: VecDeque::new(),
            level: 0.0,
            level_soft: 0.0,
            peak_hold: 0.0,
            duo_a: vec![0.0; 256],
            duo_b: vec![0.0; 256],
            bands_raw: vec![0.0; 64],
            rain: Vec::new(),
            swarm: Vec::new(),
            ridge_tick: 0,
            spin: 0.0,
            twirl: 0.0,
            swirl: 0.0,
            flown: 0.0,
            plasma: RefCell::new(Grid::default()),
            fire: RefCell::new(Grid::default()),
        }
    }

    pub fn reset(&mut self, sample_rate: u32) {
        self.spectro.reset(sample_rate);
        self.scope_buf.clear();
    }

    /// One physics tick. `raw` is the instantaneous level, `samples` the
    /// recent signal.
    pub fn feed(&mut self, samples: &VecDeque<f32>, raw: f32) {
        self.level = raw.max(self.level * 0.82);
        self.level_soft += (self.level - self.level_soft) * 0.06;
        self.peak_hold = raw.max(self.peak_hold * 0.985);
        self.spin += DT * (0.6 + self.level_soft * 5.0);
        self.twirl += DT * (0.35 + self.level_soft * 2.0);
        self.swirl += DT * (0.22 + self.level_soft * 0.9);
        self.flown = (self.flown + 0.004 + self.level_soft * 0.05) % 1024.0;
        self.spectro.push(samples);
        self.scope_buf.clear();
        self.scope_buf.extend(samples.iter().copied());

        // Band smoothing: fast attack, slow decay; peak caps fall with
        // "gravity", this is what makes bars/ridge feel alive.
        if let Some(col) = self.spectro.cols.back() {
            let fresh = crate::dsp::bands(col, self.bands.len(), self.spectro.sample_rate);
            for (i, v) in fresh.iter().enumerate() {
                let cur = self.bands[i];
                self.bands[i] = if *v > cur {
                    cur + (v - cur) * 0.55
                } else {
                    cur * 0.86
                };
                self.band_peaks[i] = (self.band_peaks[i] - 0.015).max(self.bands[i]);
            }
            for (soft, band) in self.bands_soft.iter_mut().zip(self.bands.iter()) {
                *soft += (band - *soft) * 0.08;
            }
            self.bands_raw = fresh;
        }
        // Ridge history: a fresh (unsmoothed) line every tick, snappy.
        self.ridge_tick = self.ridge_tick.wrapping_add(1);
        self.ridge.push_back(self.bands_raw.clone());
        while self.ridge.len() > 26 {
            self.ridge.pop_front();
        }
        // Ring ghosts: snapshot every ~5 ticks, keep 4 for the spin trail.
        if self.ridge_tick.is_multiple_of(5) && !self.scope_buf.is_empty() {
            // Only keep what paint_ring actually draws (it takes the last
            // 1024 samples): cloning the whole 8192-sample viz buffer here
            // was ~200 KB/s of pointless allocation churn.
            let take = 1024.min(self.scope_buf.len());
            self.ring_ghosts
                .push_back(self.scope_buf[self.scope_buf.len() - take..].to_vec());
            while self.ring_ghosts.len() > 4 {
                self.ring_ghosts.pop_front();
            }
        }

        // Duo traces: resample the triggered window into fixed screen
        // columns and exponentially smooth, solid lines, no flicker.
        if !self.scope_buf.is_empty() {
            let take = 2400.min(self.scope_buf.len());
            let region = &self.scope_buf[self.scope_buf.len() - take..];
            let offset = crate::dsp::trigger_offset(region);
            let slice = &region[offset..];
            let n = slice.len().max(1);
            let quarter = n / 4;
            let cols = self.duo_a.len();
            for c in 0..cols {
                let i = c * n / cols;
                let a = slice[i.min(n - 1)];
                let b = -slice[(i + quarter) % n] * 0.9;
                self.duo_a[c] = self.duo_a[c] * 0.55 + a * 0.45;
                self.duo_b[c] = self.duo_b[c] * 0.55 + b * 0.45;
            }
        }

        // Matrix rain: 128 virtual columns; band energy feeds drop speed,
        // loudness spawns new drops.
        if self.rain.is_empty() {
            self.rain = (0..128)
                .map(|i| {
                    (
                        crate::noise::cell_noise(i as u16, 71, 1) * 1.5,
                        0.004 + crate::noise::cell_noise(i as u16, 73, 1) * 0.02,
                    )
                })
                .collect();
        }
        let nb = self.bands.len();
        for (i, (pos, speed)) in self.rain.iter_mut().enumerate() {
            let band = self.bands[i * nb / 128];
            *pos += *speed + band * 0.06 + raw * 0.01;
            if *pos > 1.3 {
                *pos = -0.1 - crate::noise::cell_noise(i as u16, 79, self.ridge_tick) * 0.3;
                *speed = 0.004 + crate::noise::cell_noise(i as u16, 83, self.ridge_tick) * 0.02;
            }
        }

        // Particle swarm. The first version pulled everything toward the
        // centre, so it always settled into one tight ring and stayed
        // there. Now each particle keeps its own orbit radius and angular
        // speed, drifts through a slow curl-noise field, and gets thrown
        // outward by your voice, it never reaches equilibrium.
        if self.swarm.is_empty() {
            self.swarm = (0..200)
                .map(|i| {
                    let a = crate::noise::cell_noise(i as u16, 91, 1) * std::f32::consts::TAU;
                    let r = 0.04 + crate::noise::cell_noise(i as u16, 93, 1) * 0.10;
                    (
                        0.5 + a.cos() * r * 0.5,
                        0.5 + a.sin() * r,
                        0.0,
                        0.0,
                        crate::noise::cell_noise(i as u16, 97, 1),
                    )
                })
                .collect();
        }
        let t = self.ridge_tick as f32 * 0.033;
        // Everything the cloud does is scaled by how loud you are: in
        // silence it holds a small calm knot near the middle, and voice is
        // what throws it open. `raw` is the instantaneous level (the kick),
        // `self.level` the smoothed one (the sustained swell).
        let burst = raw * raw * 0.012;
        let breathe = 1.0 + (t * 0.37).sin() * 0.05 + self.level * 1.2;
        for (i, p) in self.swarm.iter_mut().enumerate() {
            let seed = i as u16;
            // Per-particle orbit: its own home radius and spin direction,
            // so the cloud has depth instead of collapsing to one circle.
            // Radii stay small, the swarm sits in the middle of the panel
            // instead of sprawling into the corners.
            let home = 0.045 + crate::noise::cell_noise(seed, 111, 1) * 0.105;
            let spin = if crate::noise::cell_noise(seed, 113, 1) > 0.5 {
                1.0
            } else {
                -1.0
            };
            let speed = 0.6 + crate::noise::cell_noise(seed, 117, 1) * 1.8;

            let (dx, dy) = (p.0 - 0.5, p.1 - 0.5);
            let dist = (dx * dx + dy * dy).sqrt().max(0.001);
            // Radial spring toward this particle's own orbit (not a point),
            // so particles hover at different distances. The pull stiffens
            // as they stray, which is what keeps the cloud centered.
            let want = home * breathe;
            let radial = (want - dist) * (0.014 + (dist - want).max(0.0) * 0.09);
            // Tangential motion keeps them circling instead of falling in.
            // This term is undamped in aggregate, so it dominates how fast
            // the cloud looks, which is why it is almost all level: barely
            // a drift in silence, a real swirl when you speak.
            let tangential = (0.0001 + self.level * 0.0014) * speed * spin;
            // Slow swirling noise field: the "playful" wander, also mostly
            // voice-driven so silence stays still.
            let wander = 0.00006 + self.level * 0.0020;
            let n1 = crate::noise::cell_noise(seed, 121, (t * 1.7) as u32) - 0.5;
            let n2 = crate::noise::cell_noise(seed, 127, (t * 1.9) as u32 + 7) - 0.5;

            p.2 += dx / dist * (radial + burst) - dy / dist * tangential + n1 * wander;
            p.3 += dy / dist * (radial + burst) + dx / dist * tangential + n2 * wander;
            // Light damping, enough to stay smooth, not enough to settle.
            p.2 *= 0.972;
            p.3 *= 0.972;
            p.0 += p.2;
            p.1 += p.3;
            // Soft walls: bounce instead of respawning, so the cloud keeps
            // its history and never blinks out all at once.
            if p.0 < 0.08 || p.0 > 0.92 {
                p.0 = p.0.clamp(0.08, 0.92);
                p.2 = -p.2 * 0.7;
            }
            if p.1 < 0.06 || p.1 > 0.94 {
                p.1 = p.1.clamp(0.06, 0.94);
                p.3 = -p.3 * 0.7;
            }
            // Hue drifts with speed so fast particles read hotter.
            p.4 = (p.4 * 0.96 + (p.2 * p.2 + p.3 * p.3).sqrt() * 6.0).min(1.0);
        }
    }
}
