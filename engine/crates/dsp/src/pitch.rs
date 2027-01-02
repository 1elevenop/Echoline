//! Two overlapping, moving read heads. One channel's clock drives both ears.
use crate::Frame;
use crate::eq::{Band, Eq, FilterType};
use crate::gain::Ramp;
use std::f32::consts::PI;

pub struct Pitch {
    delay: Vec<[f32; 2]>,
    write: usize,
    phase: f32,
    ratio: Ramp,
    blend: Ramp,
    enabled: bool,
    amount: f32,
    formants: Eq<2>,
    scratch: Vec<Frame>,
}

impl Pitch {
    pub fn new(rate: f32) -> Self {
        let mut formants = Eq::new(rate);
        formants.set_on(true);
        Self {
            delay: vec![[0.0; 2]; (rate * 0.04).ceil() as usize + 4],
            write: 0,
            phase: 0.0,
            ratio: Ramp::new(1.0, rate),
            blend: Ramp::new(0.0, rate),
            enabled: false,
            amount: 1.0,
            formants,
            scratch: vec![[0.0; 8]; 128],
        }
    }

    pub fn enable(&mut self, on: bool) {
        self.enabled = on;
        self.blend.set(if on { self.amount } else { 0.0 });
    }

    pub fn mix(&mut self, value: f32) {
        self.amount = (value + 100.0) / 200.0;
        self.enable(self.enabled);
    }

    pub fn shift(&mut self, semitones: f32) {
        self.ratio.set((semitones / 12.0).exp2());
    }

    /// Each vowel region has a cut at its reference and a peak at the requested frequency.
    pub fn formant(&mut self, band: usize, semitones: f32) {
        let hz = [580.0, 1550.0, 2850.0][band];
        let shifted = hz * (semitones / 12.0).exp2();
        let db = (semitones.abs() * 2.0).min(10.0);
        for c in 0..2 {
            for (i, (freq, gain_db)) in [(hz, -db), (shifted, db)].into_iter().enumerate() {
                let b = Band {
                    on: semitones != 0.0,
                    kind: FilterType::Peak,
                    freq,
                    gain_db,
                    q: 3.0,
                };
                self.formants.set_band(c, 2 * band + i, b);
            }
        }
    }

    fn read(&self, phase: f32) -> [f32; 2] {
        let len = self.delay.len();
        let offset = 1.0 + phase * (len - 4) as f32;
        let pos = (self.write + len - offset as usize) % len;
        let a = self.delay[pos];
        let b = self.delay[(pos + len - 1) % len];
        std::array::from_fn(|c| a[c] + offset.fract() * (b[c] - a[c]))
    }

    pub fn process(&mut self, frames: &mut [Frame]) {
        let len = self.delay.len();
        for chunk in frames.chunks_mut(self.scratch.len()) {
            let off = self.blend.is_off();
            for (i, f) in chunk.iter().enumerate() {
                self.delay[self.write] = [f[0], f[1]];
                let ratio = self.ratio.advance();
                if !off {
                    let wet = &mut self.scratch[i];
                    if ratio == 1.0 {
                        wet[..2].copy_from_slice(&f[..2]);
                    } else {
                        let a = self.read(self.phase);
                        let b = self.read((self.phase + 0.5).fract());
                        let mix = (PI * self.phase).sin().powi(2);
                        for c in 0..2 {
                            self.scratch[i][c] = b[c] + mix * (a[c] - b[c]);
                        }
                    }
                    self.phase = (self.phase + (1.0 - ratio) / (len - 4) as f32).rem_euclid(1.0);
                }
                self.write = (self.write + 1) % len;
            }
            if !off {
                self.formants.process(&mut self.scratch[..chunk.len()]);
                for (f, shifted) in chunk.iter_mut().zip(&self.scratch) {
                    let mix = self.blend.advance();
                    for c in 0..2 {
                        f[c] += mix * (shifted[c] - f[c]);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octave_steps_move_a_sine_both_ways_and_full_dry_preserves_samples() {
        let mut fx = Pitch::new(48000.0);
        let src: Vec<Frame> = (0..48000).map(|i| [0.25 * (PI * i as f32 / 48.0).sin(); 8]).collect();
        for (shift, expected) in [(12.0, 1000.0), (-12.0, 250.0), (0.0, 500.0)] {
            let mut x = src.clone();
            fx.shift(shift);
            fx.enable(true);
            for block in x.chunks_mut(47) {
                fx.process(block);
            }
            let crossings = x[12000..]
                .windows(2)
                .filter(|f| f[0][0] <= 0.0 && f[1][0] > 0.0)
                .count();
            assert!((crossings as f32 / 0.75 - expected).abs() < 2.0);
            assert!(x.iter().all(|f| f[0] == f[1] && f[0].abs() < 0.26));
        }
        fx.mix(-100.0);
        fx.formant(0, 12.0);
        fx.formant(1, -12.0);
        fx.formant(2, 8.0);
        fx.process(&mut [[0.0; 8]; 4800]);
        let mut dry = src.clone();
        fx.process(&mut dry);
        assert_eq!(dry, src);
    }
}
