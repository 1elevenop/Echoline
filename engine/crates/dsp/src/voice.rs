//! Strip effects. Allocate delay storage at clock creation and smooth all wet gains.
use crate::Frame;
use crate::gain::{Ramp, db_to_gain};
use std::f32::consts::{PI, TAU};

pub struct Modulation {
    rate: f32,
    low: [f32; 2],
    split: f32,
    low_gain: Ramp,
    high_gain: Ramp,
    body: Ramp,
    upper: [f32; 2],
    presence: f32,
    chorus: Ramp,
    phase_mix: Ramp,
    delay: Vec<[f32; 2]>,
    head: usize,
    phase: f32,
    speed: f32,
    stages: [[f32; 4]; 2],
}

impl Modulation {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            low: [0.0; 2],
            split: 1.0 - (-TAU * 800.0 / rate).exp(),
            low_gain: Ramp::new(1.0, rate),
            high_gain: Ramp::new(1.0, rate),
            body: Ramp::new(0.0, rate),
            upper: [0.0; 2],
            presence: 1.0 - (-TAU * 3400.0 / rate).exp(),
            chorus: Ramp::new(0.0, rate),
            phase_mix: Ramp::new(0.0, rate),
            delay: vec![[0.0; 2]; (rate * 0.03).ceil() as usize + 2],
            head: 0,
            phase: 0.0,
            speed: 0.5,
            stages: [[0.0; 4]; 2],
        }
    }

    pub fn set_color(&mut self, db: f32) {
        self.low_gain.set(db_to_gain(-db));
        self.high_gain.set(db_to_gain(db));
    }

    pub fn set_body(&mut self, value: f32) {
        self.body.set(db_to_gain(12.0 * (value - 0.5)) - 1.0);
    }

    pub fn set_chorus(&mut self, wet: f32) {
        self.chorus.set(wet);
    }
    pub fn set_phaser(&mut self, wet: f32) {
        self.phase_mix.set(wet);
    }
    pub fn set_speed(&mut self, hz: f32) {
        self.speed = hz;
    }

    pub fn process(&mut self, frames: &mut [Frame]) {
        let size = self.delay.len();
        for frame in frames {
            let lo = self.low_gain.advance();
            let hi = self.high_gain.advance();
            let body = self.body.advance();
            let chorus = self.chorus.advance();
            let phaser = self.phase_mix.advance();
            for (c, sample) in frame[..2].iter_mut().enumerate() {
                self.low[c] += self.split * (*sample - self.low[c]);
                let mut x = *sample * hi + self.low[c] * (lo - hi);
                self.upper[c] += self.presence * (*sample - self.upper[c]);
                x += body * (self.upper[c] - self.low[c]);
                self.delay[self.head][c] = x;
                if chorus != 0.0 || phaser != 0.0 {
                    let wave = (TAU * (self.phase + c as f32 * 0.25)).sin();
                    let delay = self.rate * (0.016 + 0.004 * wave);
                    let i = (self.head + size - delay as usize) % size;
                    let a = self.delay[i][c];
                    let b = self.delay[(i + size - 1) % size][c];
                    x += chorus * 0.5 * (a + (b - a) * delay.fract() - x);
                    let g = (PI * (1200.0 + 1000.0 * wave) / self.rate).tan();
                    let k = (1.0 - g) / (1.0 + g);
                    let mut wet = x;
                    for z in &mut self.stages[c] {
                        let out = *z - k * wet;
                        *z = wet + k * out;
                        wet = out;
                    }
                    x += phaser * 0.5 * (wet - x);
                } else {
                    self.stages[c].fill(0.0);
                }
                *sample = x;
            }
            self.head = (self.head + 1) % size;
            self.phase = (self.phase + self.speed / self.rate).fract();
        }
    }
}

/// Stereo vocal reduction using the common signal. Preserve all surround channels.
pub struct Karaoke {
    low: f32,
    high: f32,
    bass: f32,
    presence: f32,
    center: f32,
    sides: f32,
    envelope: f32,
    amount: [Ramp; 4],
}

impl Karaoke {
    pub fn new(rate: f32) -> Self {
        let pole = |hz: f32| 1.0 - (-TAU * hz / rate).exp();
        Self {
            low: pole(140.0),
            high: pole(5400.0),
            envelope: pole(12.0),
            bass: 0.0,
            presence: 0.0,
            center: 0.0,
            sides: 0.0,
            amount: std::array::from_fn(|_| Ramp::new(0.0, rate)),
        }
    }

    pub fn select(&mut self, mode: usize) {
        for (i, level) in self.amount.iter_mut().enumerate() {
            level.set(if i + 1 == mode { 1.0 } else { 0.0 });
        }
    }

    pub fn process(&mut self, frames: &mut [Frame]) {
        for f in frames {
            let mid = 0.5 * (f[0] + f[1]);
            let side = 0.5 * (f[0] - f[1]);
            self.bass += self.low * (mid - self.bass);
            self.presence += self.high * (mid - self.presence);
            self.center += self.envelope * (mid.abs() - self.center);
            self.sides += self.envelope * (side.abs() - self.sides);
            let common = ((self.center - self.sides) / (self.center + 1e-8)).clamp(0.0, 1.0);
            let removed = self.amount[0].advance() * mid
                + self.amount[1].advance() * (mid - self.bass)
                + self.amount[2].advance() * (self.presence - self.bass)
                + self.amount[3].advance() * mid * common;
            f[0] -= removed;
            f[1] -= removed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modulation_is_transparent_when_off_and_bounded_at_all_rates() {
        for rate in [44100.0, 48000.0, 96000.0, 192000.0] {
            let mut fx = Modulation::new(rate);
            let mut x = vec![[0.1; 8]; 16000];
            fx.process(&mut x);
            assert!(x.iter().all(|v| *v == [0.1; 8]));
            fx.set_chorus(1.0);
            fx.set_phaser(1.0);
            fx.set_color(6.0);
            fx.set_speed(8.0);
            x.fill([0.0; 8]);
            x[3000][0] = 0.5;
            fx.process(&mut x);
            assert!(x.iter().all(|f| f[0].is_finite() && f[0].abs() < 2.0));
            assert!(x[3200..].iter().any(|f| f[0].abs() > 0.001));
            assert!(x.iter().all(|f| f[2..] == [0.0; 6]));
        }
    }

    #[test]
    fn karaoke_reduces_center_and_preserves_side_and_surround() {
        for mode in 1..=4 {
            let mut fx = Karaoke::new(48000.0);
            fx.select(mode);
            let mut frames = vec![[0.25; 8]; 24000];
            for (i, f) in frames.iter_mut().enumerate() {
                f[0] = 0.3 * (TAU * 900.0 * i as f32 / 48000.0).sin();
                f[1] = f[0];
            }
            fx.process(&mut frames);
            let rms = (frames[12000..].iter().map(|f| f[0] * f[0]).sum::<f32>() / 12000.0).sqrt();
            assert!(rms < 0.09, "{mode}: {rms}");
            assert!(frames.iter().all(|f| f[2..] == [0.25; 6]));
            frames.fill([0.0; 8]);
            for f in &mut frames {
                f[0] = 0.3;
                f[1] = -0.3;
            }
            fx.process(&mut frames);
            assert!((frames[22000][0] - 0.3).abs() < 1e-6);
        }
    }
}
