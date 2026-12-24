//! Where speech is and where it is not: the pauses that live words, subtitles
//! and meetings cut audio at. No model behind it, only loudness against the
//! room's own noise, which is enough to find a breath between two phrases.

use crate::audio::RECORD_RATE;

/// Everything here works in frames of 20 ms at 16 kHz.
pub(crate) const FRAME: usize = RECORD_RATE as usize / 50;

/// Frames in `ms` milliseconds.
pub(crate) const fn frames(ms: usize) -> usize {
    ms / 20
}

/// Tells speech from room noise, one frame at a time.
pub(crate) struct Vad {
    /// The room's own loudness: follows quiet down fast and noise up slowly,
    /// so a whisper in a quiet room counts and a fan does not.
    floor: f32,
}

impl Vad {
    pub fn new() -> Vad {
        Vad { floor: 0.002 }
    }

    /// The frame's loudness, and whether someone is talking in it.
    pub fn hear(&mut self, frame: &[f32]) -> (f32, bool) {
        let loud = rms(frame);
        if loud < self.floor {
            self.floor += (loud - self.floor) * 0.3;
        } else {
            self.floor *= 1.004;
        }
        self.floor = self.floor.clamp(0.0003, 0.015);
        (loud, loud > (self.floor * 3.5).max(0.0012))
    }
}

/// Loudness of some samples (root mean square, 0.0 to 1.0).
pub(crate) fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// The quietest place in `loud` (one value per frame) between `from` and
/// `to`, over a tenth of a second: where a phrase that never pauses is cut.
pub(crate) fn quietest(loud: &[f32], from: usize, to: usize) -> usize {
    const SPAN: usize = 5;
    let to = to.min(loud.len());
    if to < from + SPAN {
        return to;
    }
    let sum = |i: usize| loud[i..i + SPAN].iter().sum::<f32>();
    (from..=to - SPAN)
        .min_by(|a, b| sum(*a).total_cmp(&sum(*b)))
        .map_or(to, |i| i + SPAN / 2)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// `ms` of something voiced, loud enough to count.
    pub(crate) fn voice(ms: usize) -> Vec<f32> {
        (0..ms * 16)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                (t * 900.0).sin() * 0.2 * (0.6 + 0.4 * (t * 25.0).sin())
            })
            .collect()
    }

    /// `ms` of a quiet room.
    pub(crate) fn hush(ms: usize) -> Vec<f32> {
        (0..ms * 16)
            .map(|i| ((i * 7919 % 101) as f32 / 101.0 - 0.5) * 0.001)
            .collect()
    }

    fn talking(vad: &mut Vad, samples: &[f32]) -> usize {
        let (frames, _) = samples.as_chunks::<FRAME>();
        frames.iter().filter(|f| vad.hear(*f).1).count()
    }

    #[test]
    fn a_voice_counts_and_a_room_does_not() {
        let mut vad = Vad::new();
        assert_eq!(talking(&mut vad, &hush(2000)), 0);
        assert!(talking(&mut vad, &voice(1000)) > 45);
        assert_eq!(talking(&mut vad, &hush(1000)), 0);
        // A whisper: far quieter, still above the room.
        let whisper: Vec<f32> = voice(1000).iter().map(|s| s * 0.08).collect();
        assert!(talking(&mut vad, &whisper) > 40);
        // A steady fan stops counting once it has been heard for a while.
        let fan: Vec<f32> = hush(20_000).iter().map(|s| s * 20.0).collect();
        talking(&mut vad, &fan);
        assert_eq!(talking(&mut vad, &fan), 0);
    }

    #[test]
    fn the_quietest_place_is_found() {
        let mut loud = vec![0.2; 100];
        loud[60..66].fill(0.01);
        assert!((60..67).contains(&quietest(&loud, 30, 100)));
        assert_eq!(quietest(&loud, 98, 100), 100);
    }
}
