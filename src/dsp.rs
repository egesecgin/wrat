use realfft::{RealFftPlanner, RealToComplex};
use std::collections::VecDeque;
use std::sync::Arc;

/// FFT window size. 2048 @ 16 kHz ≈ 7.8 Hz bins, @ 48 kHz ≈ 23 Hz bins —
/// plenty for a visual spectrogram while staying cheap per frame.
pub const FFT_SIZE: usize = 2048;

/// Longest spectrogram history we keep (columns). Wider than any sane terminal.
const MAX_COLS: usize = 600;

/// Rolling spectrogram: one FFT per UI tick, columns scroll left.
pub struct Spectro {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    output: Vec<realfft::num_complex::Complex<f32>>,
    /// Each column is the full magnitude spectrum, normalized 0.0..1.0.
    pub cols: VecDeque<Vec<f32>>,
    pub sample_rate: u32,
}

impl Spectro {
    pub fn new(sample_rate: u32) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let input = fft.make_input_vec();
        let output = fft.make_output_vec();
        Spectro {
            fft,
            window: hann(FFT_SIZE),
            input,
            output,
            cols: VecDeque::new(),
            sample_rate,
        }
    }

    pub fn reset(&mut self, sample_rate: u32) {
        self.cols.clear();
        self.sample_rate = sample_rate;
    }

    /// Feed the latest audio; `recent` must hold at least FFT_SIZE samples
    /// (we take the newest FFT_SIZE of whatever is passed).
    pub fn push(&mut self, recent: &VecDeque<f32>) {
        if recent.len() < FFT_SIZE {
            return;
        }
        let skip = recent.len() - FFT_SIZE;
        for (i, s) in recent.iter().skip(skip).enumerate() {
            self.input[i] = s * self.window[i];
        }
        if self.fft.process(&mut self.input, &mut self.output).is_err() {
            return;
        }
        let scale = 2.0 / FFT_SIZE as f32;
        let col: Vec<f32> = self
            .output
            .iter()
            .map(|c| {
                let mag = (c.re * c.re + c.im * c.im).sqrt() * scale;
                let db = 20.0 * (mag + 1e-10).log10();
                // Map roughly -70 dB..-10 dB onto 0..1 — tuned for speech at
                // normal mic gain so quiet rooms stay dark and voice glows.
                ((db + 70.0) / 60.0).clamp(0.0, 1.0)
            })
            .collect();
        if self.cols.len() >= MAX_COLS {
            self.cols.pop_front();
        }
        self.cols.push_back(col);
    }
}

fn hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let x = (2.0 * std::f32::consts::PI * i as f32) / n as f32;
            0.5 * (1.0 - x.cos())
        })
        .collect()
}

/// Collapse a magnitude column into `n` log-spaced frequency bands (0..1) —
/// the shared food for the bars / ridge / rings visualizers.
pub fn bands(col: &[f32], n: usize, sample_rate: u32) -> Vec<f32> {
    let sr = sample_rate as f32;
    let bin_hz = sr / FFT_SIZE as f32;
    let f_min = 40.0f32;
    let f_max = (sr / 2.0).clamp(1000.0, 12_000.0);
    (0..n)
        .map(|i| {
            let t0 = i as f32 / n as f32;
            let t1 = (i + 1) as f32 / n as f32;
            let b0 = (f_min * (f_max / f_min).powf(t0) / bin_hz) as usize;
            let b1 = ((f_min * (f_max / f_min).powf(t1) / bin_hz) as usize).max(b0 + 1);
            let end = b1.min(col.len());
            if b0 >= end {
                0.0
            } else {
                col[b0..end].iter().copied().fold(0.0f32, f32::max)
            }
        })
        .collect()
}

/// Find a rising zero crossing in the first half of the buffer so the
/// oscilloscope trace holds still instead of swimming (scope-tui's trick).
pub fn trigger_offset(data: &[f32]) -> usize {
    let limit = data.len() / 2;
    for i in 1..limit {
        if data[i - 1] <= 0.0 && data[i] > 0.0 {
            return i;
        }
    }
    0
}
