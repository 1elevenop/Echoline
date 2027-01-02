//! Head-relative point source for a mic pair. The far ear hears a delayed,
//! shaded signal. Rear position and elevation add broad spectral dips.
use crate::Frame;
use crate::gain::Ramp;
use std::f32::consts::TAU;

pub struct Headphones {
    rate: f32,
    history: Vec<f32>,
    cursor: usize,
    x: Ramp,
    y: Ramp,
    z: Ramp,
    blend: Ramp,
    shadow: [f32; 2],
    poles: [f32; 4],
    low: f32,
    mid: f32,
    high: f32,
}

impl Headphones {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            history: vec![0.0; (rate * 0.0007).ceil() as usize + 2],
            cursor: 0,
            x: Ramp::new(0.0, rate),
            y: Ramp::new(0.0, rate),
            z: Ramp::new(0.0, rate),
            blend: Ramp::new(0.0, rate),
            shadow: [0.0; 2],
            poles: [1700.0, 2400.0, 5500.0, 10500.0].map(|f| 1.0 - (-TAU * f / rate).exp()),
            low: 0.0,
            mid: 0.0,
            high: 0.0,
        }
    }

    pub fn set(&mut self, x: f32, y: f32, z: f32, enabled: bool) {
        self.x.set(x);
        self.y.set(y);
        self.z.set(z);
        self.blend.set(if enabled { 1.0 } else { 0.0 });
    }

    pub fn process(&mut self, frames: &mut [Frame]) {
        let len = self.history.len();
        for frame in frames {
            let x = self.x.advance();
            let y = self.y.advance();
            let z = self.z.advance();
            let dry = (frame[0] + frame[1]) * 0.5;
            self.low += self.poles[1] * (dry - self.low);
            self.mid += self.poles[2] * (dry - self.mid);
            self.high += self.poles[3] * (dry - self.high);
            let elevation = z.max(0.0) * (self.high - self.mid) + (-z).max(0.0) * (self.mid - self.low);
            self.history[self.cursor] = dry - 0.55 * (-y).max(0.0) * (dry - self.low) - 0.7 * elevation;
            let wet = self.blend.advance();
            if wet > 0.0 {
                let lateral = x / (1.0 + y * y + z * z).sqrt();
                for (c, sample) in frame[..2].iter_mut().enumerate() {
                    let far = if c == 0 { lateral.max(0.0) } else { (-lateral).max(0.0) };
                    let offset = self.rate * 0.00065 * far;
                    let index = (self.cursor + len - offset as usize) % len;
                    let a = self.history[index];
                    let b = self.history[(index + len - 1) % len];
                    let delayed = a + (b - a) * offset.fract();
                    self.shadow[c] += self.poles[0] * (delayed - self.shadow[c]);
                    let ear = (delayed + 0.8 * far * (self.shadow[c] - delayed)) * (1.0 - 0.3 * far);
                    *sample += wet * (ear - *sample);
                }
            } else {
                self.shadow.fill(0.0);
            }
            self.cursor = (self.cursor + 1) % len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_ear_delays_and_bypass() {
        for rate in [44100.0, 48000.0, 96000.0, 192000.0] {
            let mut left = Headphones::new(rate);
            let mut right = Headphones::new(rate);
            let mut frames = vec![[0.0; 8]; 8192];
            frames[0][0] = 0.25;
            left.process(&mut frames);
            assert_eq!(frames[0][..2], [0.25, 0.0]);
            left.set(-1.0, 0.0, 0.0, true);
            right.set(1.0, 0.0, 0.0, true);
            frames.fill([0.0; 8]);
            frames[6000] = [0.5; 8];
            let mut mirror = frames.clone();
            left.process(&mut frames);
            for block in mirror.chunks_mut(53) {
                right.process(block);
            }
            assert_eq!(frames[6000][0], 0.5);
            assert_eq!(frames[6000][1], 0.0);
            let start = 6000 + (rate * 0.00065) as usize;
            assert!(frames[start..start + 2].iter().any(|f| f[1] > 0.02));
            for (a, b) in frames.iter().zip(mirror) {
                assert_eq!((a[0], a[1]), (b[1], b[0]));
                assert_eq!(a[2..], b[2..]);
            }
        }
    }
}
