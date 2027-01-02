//! Linked stereo noise reduction. Measure the next 10 ms in bands and apply the
//! resulting gain to the oldest frame. A temporary rise freezes the floor estimate.
use crate::Frame;
use crate::gain::Ramp;
use std::f32::consts::TAU;

const BANDS: usize = 8;
type Split = [[f32; 2]; BANDS];

pub struct Denoiser {
    history: Vec<Split>,
    cursor: usize,
    filters: [[f32; 2]; BANDS - 1],
    poles: [f32; BANDS - 1],
    levels: [f32; BANDS],
    floor: [f32; BANDS],
    gains: [f32; BANDS],
    attack: f32,
    release: f32,
    adapt: f32,
    track: f32,
    amount: f32,
    threshold: f32,
    bypass: bool,
    mix: Ramp,
}

impl Denoiser {
    pub fn new(rate: f32) -> Self {
        let pole = |seconds: f32| 1.0 - (-1.0 / (seconds * rate)).exp();
        Self {
            history: vec![[[0.0; 2]; BANDS]; (rate * 0.01).round() as usize],
            cursor: 0,
            filters: [[0.0; 2]; BANDS - 1],
            poles: [100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0].map(|hz| 1.0 - (-TAU * hz / rate).exp()),
            levels: [0.0; BANDS],
            floor: [1e-8; BANDS],
            gains: [1.0; BANDS],
            attack: pole(0.001),
            release: pole(0.04),
            adapt: pole(0.2),
            track: pole(0.004),
            amount: 0.0,
            threshold: 5.0,
            bypass: false,
            mix: Ramp::new(0.0, rate),
        }
    }

    pub fn set_amount(&mut self, amount: f32) {
        self.amount = amount;
        self.set_bypass(self.bypass);
    }

    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass = bypass;
        self.mix.set(if bypass || self.amount == 0.0 { 0.0 } else { 1.0 });
    }

    pub fn set_threshold(&mut self, threshold: f32) {
        self.threshold = threshold;
    }

    pub fn latency_frames(&self) -> usize {
        if self.mix.is_off() { 0 } else { self.history.len() }
    }

    pub fn process(&mut self, frames: &mut [Frame]) {
        let strength = (self.amount * 0.095).min(0.95);
        let ceiling = 10.0_f32.powf(-7.0 + self.threshold * 0.45);
        for frame in frames {
            let mut previous = [0.0; 2];
            let mut out = [0.0; 2];
            let wet = self.mix.advance();
            for band in 0..BANDS {
                let mut power = 0.0;
                for c in 0..2 {
                    let value = if band == BANDS - 1 {
                        frame[c]
                    } else {
                        let lp = &mut self.filters[band][c];
                        *lp += self.poles[band] * (frame[c] - *lp);
                        *lp
                    };
                    let component = value - previous[c];
                    previous[c] = value;
                    power += 0.5 * component * component;
                    out[c] += self.gains[band] * self.history[self.cursor][band][c];
                    self.history[self.cursor][band][c] = component;
                }
                let energy = &mut self.levels[band];
                *energy += self.track * (power - *energy);
                let noise = &mut self.floor[band];
                let speed = if *energy < *noise { self.release } else { self.adapt };
                *noise += speed * (energy.min(ceiling) - *noise);
                let mask = (1.5 * *noise / (*energy + 1e-12)).clamp(0.0, 1.0);
                let target = 1.0 - strength * mask;
                let g = &mut self.gains[band];
                *g += (if target > *g { self.attack } else { self.release }) * (target - *g);
            }
            self.cursor = (self.cursor + 1) % self.history.len();
            if wet > 0.0 {
                for c in 0..2 {
                    frame[c] += wet * (out[c] - frame[c]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_latency_when_off_and_one_hundredth_second_when_on() {
        for hz in [44100, 48000, 96000, 192000] {
            let mut fx = Denoiser::new(hz as f32);
            let mut frames = vec![[0.0; 8]; hz / 8];
            frames[0][0] = 0.25;
            fx.process(&mut frames);
            assert_eq!(fx.latency_frames(), 0);
            assert_eq!(frames[0][0], 0.25);
            fx.set_amount(8.0);
            fx.process(&mut frames);
            frames.fill([0.0; 8]);
            frames[0][0] = 0.5;
            fx.process(&mut frames);
            assert_eq!(fx.latency_frames(), hz / 100);
            assert!(frames[..hz / 100].iter().all(|f| f[0].abs() < 1e-5));
            assert!(frames[hz / 100][0] > 0.45);
            fx.set_bypass(true);
            fx.process(&mut frames);
            assert_eq!(fx.latency_frames(), 0);
        }
    }

    #[test]
    fn steady_hiss_is_attenuated_and_loud_onsets_survive() {
        let mut fx = Denoiser::new(48000.0);
        fx.set_amount(10.0);
        let mut seed = 12u32;
        let mut frames = vec![[0.0; 8]; 48000];
        for f in &mut frames {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            f[0] = (seed as i32 as f32) / i32::MAX as f32 * 0.005;
        }
        let energy = |x: &[Frame]| x.iter().map(|f| f[0] * f[0]).sum::<f32>();
        let before = energy(&frames[24000..]);
        frames[45000][0] = 0.4;
        for block in frames.chunks_mut(113) {
            fx.process(block);
        }
        assert!(energy(&frames[24000..44000]) < 0.16 * before);
        assert!(frames[45480][0] > 0.35);
    }
}
