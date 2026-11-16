//! Deterministic noise and seeds shared by the scene physics and both UIs.

/// Cheap deterministic per-cell noise, no rng state, twinkles over time.
pub fn cell_noise(x: u16, y: u16, salt: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374_761_393)
        ^ (y as u32).wrapping_mul(668_265_263)
        ^ salt.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h >> 8) & 0xffff) as f32 / 65_535.0
}
