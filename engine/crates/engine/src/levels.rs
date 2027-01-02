//! The levels page: shared memory that the app reads without asking the engine.
//!
//! The layout is fixed, little-endian, for readers in other languages (all offsets in bytes):
//! 0 magic "ELVL", 4 version (1), 8 size, 12 counter, 16 sample rate, 20 zero, 24 frames mixed (u64),
//! then f32 values: 32 strip input [8][8], 288 strip output [8][8], 544 bus [8][8],
//! 800 compressor reduction in dB [5], 820 gate gain [5]. Total 840.
//!
//! The counter is odd while the engine writes. A reader copies the page and takes it only when
//! the counter was even and the same before and after.

use echoline_mixer::{BUSES, HARDWARE_STRIPS, Meters, STRIPS};
use std::sync::atomic::{AtomicU32, Ordering, fence};

pub const SIZE: usize = 840;
const WORDS: usize = SIZE / 4;
const MAGIC: u32 = u32::from_le_bytes(*b"ELVL");
const COUNTER: usize = 3;
const FIRST_LEVEL: usize = 8;
const PEAKS: usize = (2 * STRIPS + BUSES) * 8;

/// A peak falls by this factor per update, so a reader that looks less often still sees it.
const FALL: f32 = 0.8;

pub struct Page<'a> {
    words: &'a [AtomicU32],
    peaks: [f32; PEAKS],
}

impl<'a> Page<'a> {
    pub fn new(words: &'a [AtomicU32]) -> Self {
        assert_eq!(words.len(), WORDS);
        for (i, v) in [MAGIC, 1, SIZE as u32, 0].into_iter().enumerate() {
            words[i].store(v, Ordering::Relaxed);
        }
        Self {
            words,
            peaks: [0.0; PEAKS],
        }
    }

    /// Call it about 50 times a second. It resets the meters, so nobody else may read them.
    pub fn update(&mut self, m: &Meters, rate: u32) {
        let new = (0..STRIPS)
            .map(|i| m.take_strip_in(i))
            .chain((0..STRIPS).map(|i| m.take_strip_out(i)))
            .chain((0..BUSES).map(|i| m.take_bus(i)))
            .flatten();
        for (p, x) in self.peaks.iter_mut().zip(new) {
            *p = if *p * FALL < 1e-6 { x } else { x.max(*p * FALL) };
        }
        let w = self.words;
        let n = w[COUNTER].load(Ordering::Relaxed);
        w[COUNTER].store(n.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        w[4].store(rate, Ordering::Relaxed);
        let frames = m.frames();
        w[6].store(frames as u32, Ordering::Relaxed);
        w[7].store((frames >> 32) as u32, Ordering::Relaxed);
        let dynamics = (0..HARDWARE_STRIPS)
            .map(|i| m.comp_reduction_db(i))
            .chain((0..HARDWARE_STRIPS).map(|i| m.gate_gain(i)));
        for (to, x) in w[FIRST_LEVEL..].iter().zip(self.peaks.iter().copied().chain(dynamics)) {
            to.store(x.to_bits(), Ordering::Relaxed);
        }
        w[COUNTER].store(n.wrapping_add(2), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_mixer::{State, create};

    #[test]
    fn the_layout_is_as_documented() {
        let (c, mut m) = create(State::default(), 48000.0);
        let x = vec![[0.5f32; 8]; 4800];
        let silent = vec![[0.0f32; 8]; 4800];
        let input = std::array::from_fn(|i| if i == 5 { &x[..] } else { &silent[..] });
        let mut out = vec![vec![[0.0f32; 8]; 4800]; 8];
        let mut it = out.iter_mut();
        m.process(&input, &mut std::array::from_fn(|_| &mut it.next().unwrap()[..]));
        let words: Vec<AtomicU32> = (0..WORDS).map(|_| AtomicU32::new(0)).collect();
        let mut p = Page::new(&words);
        p.update(c.meters(), 48000);
        let raw = |byte: usize| words[byte / 4].load(Ordering::Relaxed);
        let level = |byte: usize| f32::from_bits(raw(byte));
        assert_eq!((raw(0), raw(4), raw(8), raw(12)), (MAGIC, 1, 840, 2));
        assert_eq!((raw(16), raw(24), raw(28)), (48000, 4800, 0));
        assert_eq!(level(32 + 5 * 32 + 7 * 4), 0.5);
        assert_eq!(level(288 + 5 * 32), 0.5);
        assert_eq!(level(544), 0.5);
        assert_eq!(level(544 + 32), 0.0);
        assert_eq!(level(820 + 4 * 4), 1.0);
        p.update(c.meters(), 48000);
        assert_eq!(level(544), 0.4);
        assert_eq!(raw(12), 4);
    }
}
