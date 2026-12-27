//! Decibels, click-free gain changes and the channel delay line.

use crate::{CHANNELS, Frame, RAMP_SECONDS};

/// A fader at this value or below is silent.
pub const SILENCE_DB: f32 = -60.0;

pub fn db_to_gain(db: f32) -> f32 {
    // exp is about twice as fast as powf, and the compressor calls this for every sample.
    (db * (std::f32::consts::LN_10 / 20.0)).exp()
}

/// Fader position to gain: the bottom of the fader is real silence.
pub fn fader_to_gain(db: f32) -> f32 {
    if db <= SILENCE_DB { 0.0 } else { db_to_gain(db) }
}

pub fn gain_to_db(gain: f32) -> f32 {
    gain.max(1e-10).ln() * (20.0 / std::f32::consts::LN_10)
}

pub(crate) fn ramp_frames(rate: f32) -> u32 {
    (rate * RAMP_SECONDS) as u32
}

/// A value that moves to its target in a straight line.
#[derive(Clone, Copy, Debug)]
pub struct Ramp {
    value: f32,
    target: f32,
    step: f32,
    left: u32,
    frames: u32,
}

impl Ramp {
    pub fn new(value: f32, rate: f32) -> Self {
        Self {
            value,
            target: value,
            step: 0.0,
            left: 0,
            frames: ramp_frames(rate).max(1),
        }
    }

    pub fn set(&mut self, target: f32) {
        if target == self.target {
            return;
        }
        self.target = target;
        self.left = self.frames;
        self.step = (target - self.value) / self.frames as f32;
    }

    /// Jumps to `value`, for a path that is silent or off anyway.
    pub fn restarted(&self, value: f32) -> Self {
        Self {
            value,
            target: value,
            step: 0.0,
            left: 0,
            frames: self.frames,
        }
    }

    pub fn settled(&self) -> bool {
        self.left == 0
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Settled at zero: this path is silent and can be skipped.
    pub fn is_off(&self) -> bool {
        self.left == 0 && self.value == 0.0
    }

    #[inline]
    pub fn advance(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.value = if self.left == 0 {
                self.target
            } else {
                self.value + self.step
            };
        }
        self.value
    }

    /// Adds `src` times the gain to `dst`.
    pub fn mix_into(&mut self, src: &[Frame], dst: &mut [Frame]) {
        if self.is_off() {
            return;
        }
        if self.settled() {
            let g = self.value;
            for (d, s) in dst.iter_mut().zip(src) {
                for c in 0..CHANNELS {
                    d[c] += s[c] * g;
                }
            }
        } else {
            for (d, s) in dst.iter_mut().zip(src) {
                let g = self.advance();
                for c in 0..CHANNELS {
                    d[c] += s[c] * g;
                }
            }
        }
    }

    /// Multiplies the block by the gain.
    pub fn apply(&mut self, block: &mut [Frame]) {
        if self.settled() && self.value == 1.0 {
            return;
        }
        for f in block {
            let g = self.advance();
            for x in f {
                *x *= g;
            }
        }
    }
}

/// A delay per channel, up to a fixed maximum. A change fades from the old delay to the new one.
pub struct ChannelDelay {
    line: Vec<Frame>,
    at: usize,
    now: [usize; CHANNELS],
    /// Where the running fade goes; a newer `next` waits until it is done.
    to: [usize; CHANNELS],
    next: [usize; CHANNELS],
    fade: [u32; CHANNELS],
    frames: u32,
}

impl ChannelDelay {
    pub fn new(max_seconds: f32, rate: f32) -> Self {
        Self {
            line: vec![[0.0; CHANNELS]; (max_seconds * rate).ceil() as usize + 1],
            at: 0,
            now: [0; CHANNELS],
            to: [0; CHANNELS],
            next: [0; CHANNELS],
            fade: [0; CHANNELS],
            frames: ramp_frames(rate).max(1),
        }
    }

    pub fn set(&mut self, channel: usize, frames: usize) {
        self.next[channel] = frames.min(self.line.len() - 1);
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        let len = self.line.len();
        let idle = self.now == [0; CHANNELS] && self.next == [0; CHANNELS];
        for f in block {
            self.line[self.at] = *f;
            if !idle {
                for c in 0..CHANNELS {
                    if self.fade[c] == 0 && self.now[c] != self.next[c] {
                        self.fade[c] = self.frames;
                        self.to[c] = self.next[c];
                    }
                    let old = self.line[(self.at + len - self.now[c]) % len][c];
                    f[c] = if self.fade[c] > 0 {
                        let new = self.line[(self.at + len - self.to[c]) % len][c];
                        let mix = self.fade[c] as f32 / self.frames as f32;
                        self.fade[c] -= 1;
                        if self.fade[c] == 0 {
                            self.now[c] = self.to[c];
                        }
                        old * mix + new * (1.0 - mix)
                    } else {
                        old
                    };
                }
            }
            self.at = if self.at + 1 == len { 0 } else { self.at + 1 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decibels() {
        assert!((db_to_gain(-20.0) - 0.1).abs() < 1e-6);
        assert!((gain_to_db(0.5) + 6.0206).abs() < 1e-3);
        assert_eq!(fader_to_gain(-60.0), 0.0);
        assert_eq!(fader_to_gain(0.0), 1.0);
    }

    #[test]
    fn ramp_reaches_the_target_exactly_in_5_ms() {
        let mut r = Ramp::new(0.0, 48000.0);
        r.set(0.7);
        let v: Vec<f32> = (0..240).map(|_| r.advance()).collect();
        assert_eq!(v[239], 0.7);
        assert!(r.settled());
        assert!(v.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] < 0.7 / 200.0));
    }

    #[test]
    fn delay_is_exact_per_channel() {
        let mut d = ChannelDelay::new(0.5, 48000.0);
        d.set(1, 100);
        d.set(2, 24000);
        let mut warm = vec![[0.0; 8]; 1000];
        d.process(&mut warm);
        let mut x = vec![[0.0; 8]; 24100];
        x[0] = [1.0; 8];
        for part in x.chunks_mut(77) {
            d.process(part);
        }
        assert_eq!((x[0][0], x[100][1], x[24000][2]), (1.0, 1.0, 1.0));
        assert_eq!(
            x.iter().map(|f| f.iter().map(|v| v.abs()).sum::<f32>()).sum::<f32>(),
            8.0
        );
    }
}
