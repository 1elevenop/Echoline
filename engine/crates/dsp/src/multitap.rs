//! Stereo delay with 8 taps on a musical timeline.

use crate::gain::{Ramp, Sleep, Tap, fader_to_gain, ramp_frames};
use crate::{CHANNELS, Frame};
use std::f32::consts::TAU;

pub const TAPS: usize = 8;
pub const MAX_TAP_MS: f32 = 2000.0;
pub const MAX_PRE_MS: f32 = 1000.0;
pub const MAX_RATIO: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapSettings {
    pub on: bool,
    pub ms: f32,
    pub gain_db: f32,
    /// -1 left .. 1 right.
    pub pan: f32,
    /// 20000 = off.
    pub low_pass: f32,
    /// 20 = off.
    pub high_pass: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DelaySettings {
    pub on: bool,
    pub dry_db: f32,
    pub wet_db: f32,
    pub pre_ms: f32,
    /// 0..95 %: how much of the output goes back into the input.
    pub feedback: f32,
    /// Stretches all tap times.
    pub ratio: f32,
    pub taps: [TapSettings; TAPS],
}

impl Default for DelaySettings {
    fn default() -> Self {
        Self {
            on: true,
            dry_db: -60.0,
            wet_db: 0.0,
            pre_ms: 0.0,
            feedback: 0.0,
            ratio: 1.0,
            taps: std::array::from_fn(|k| TapSettings {
                on: k < 2,
                ms: 250.0 * (k + 1) as f32,
                gain_db: -3.0 * (k + 1) as f32,
                pan: 0.0,
                low_pass: 20000.0,
                high_pass: 20.0,
            }),
        }
    }
}

struct TapState {
    tap: Tap,
    left: Ramp,
    right: Ramp,
    /// One-pole filters: 1 = no low pass, 0 = no high pass.
    low: f32,
    high: f32,
    low_state: [f32; 2],
    high_state: [f32; 2],
}

pub struct MultiTap {
    s: DelaySettings,
    rate: f32,
    line: Vec<[f32; 2]>,
    at: usize,
    taps: [TapState; TAPS],
    input: Ramp,
    dry: Ramp,
    wet: Ramp,
    feedback: Ramp,
    back: [f32; 2],
    fade: u32,
    sleep: Sleep,
}

impl MultiTap {
    pub fn new(rate: f32) -> Self {
        let len = ((MAX_TAP_MS * MAX_RATIO + MAX_PRE_MS) * 0.001 * rate) as usize + 2;
        let ramp = Ramp::new(0.0, rate);
        let mut d = Self {
            s: DelaySettings::default(),
            rate,
            line: vec![[0.0; 2]; len],
            at: 0,
            taps: std::array::from_fn(|_| TapState {
                tap: Tap::default(),
                left: ramp,
                right: ramp,
                low: 1.0,
                high: 0.0,
                low_state: [0.0; 2],
                high_state: [0.0; 2],
            }),
            input: ramp,
            dry: ramp,
            wet: ramp,
            feedback: ramp,
            back: [0.0; 2],
            fade: ramp_frames(rate).max(1),
            sleep: Sleep::new(len),
        };
        d.set(DelaySettings::default());
        d
    }

    pub fn settings(&self) -> DelaySettings {
        self.s
    }

    pub fn set(&mut self, s: DelaySettings) {
        self.s = s;
        let level = f32::from(u8::from(s.on));
        self.input.set(level);
        self.dry.set(level * fader_to_gain(s.dry_db));
        self.wet.set(level * fader_to_gain(s.wet_db));
        let mut sum = 0.0;
        for (t, x) in self.taps.iter_mut().zip(&s.taps) {
            t.tap
                .set(((s.pre_ms + x.ms * s.ratio) * 0.001 * self.rate).round() as usize);
            let g = if x.on { fader_to_gain(x.gain_db) } else { 0.0 };
            sum += g;
            t.left.set(g * (1.0 - x.pan).min(1.0));
            t.right.set(g * (1.0 + x.pan).min(1.0));
            let pole = |f: f32| 1.0 - (-TAU * f / self.rate).exp();
            t.low = if x.low_pass >= 20000.0 { 1.0 } else { pole(x.low_pass) };
            t.high = if x.high_pass <= 20.0 { 0.0 } else { pole(x.high_pass) };
        }
        // Several taps add up. Dividing by their sum keeps the loop below 1 for every setting,
        // so the echoes always die away.
        self.feedback.set(s.feedback * 0.01 / sum.max(1.0));
    }

    /// Works on channels 0 and 1.
    pub fn process(&mut self, block: &mut [Frame]) {
        if self.sleep.sleeps(block) {
            // Silent: new settings apply at once, or they would fade in under the next sound.
            for t in &mut self.taps {
                t.tap.finish();
                t.left.finish();
                t.right.finish();
            }
            for r in [&mut self.input, &mut self.dry, &mut self.wet, &mut self.feedback] {
                r.finish();
            }
            block.fill([0.0; CHANNELS]);
            return;
        }
        for f in block.iter_mut() {
            let (input, fb) = (self.input.advance(), self.feedback.advance());
            let x = [f[0] * input + self.back[0] * fb, f[1] * input + self.back[1] * fb];
            self.line[self.at] = x;
            let mut out = [0.0f32; 2];
            for t in &mut self.taps {
                if t.left.is_off() && t.right.is_off() {
                    continue;
                }
                let v = t.tap.read(&self.line, self.at, self.fade);
                let g = [t.left.advance(), t.right.advance()];
                for c in 0..2 {
                    t.low_state[c] += t.low * (v[c] - t.low_state[c]);
                    let low = t.low_state[c];
                    t.high_state[c] += t.high * (low - t.high_state[c]);
                    out[c] += g[c] * (low - t.high_state[c]);
                }
            }
            self.back = out;
            self.at = if self.at + 1 == self.line.len() { 0 } else { self.at + 1 };
            let (dry, wet) = (self.dry.advance(), self.wet.advance());
            for c in 0..2 {
                f[c] = f[c] * dry + out[c] * wet;
            }
        }
        // The level inside the loop counts, not the output: "wet" may be turned down.
        if self.back[0].abs().max(self.back[1].abs()) < 1e-6 {
            self.sleep.note_output(block);
        }
    }
}

/// Length of a note in ms. `note_ms(120.0, 1, 4)` is a quarter note at 120 BPM: 500 ms.
pub fn note_ms(bpm: f32, count: u32, of: u32) -> f32 {
    60000.0 / bpm * 4.0 * count as f32 / of as f32
}

#[cfg(test)]
mod tests {
    use super::{Frame, *};
    use echoline_testkit::{channel, max_step, noise, on_channels, peak, sine};

    fn tap(ms: f32, gain_db: f32, pan: f32) -> TapSettings {
        TapSettings {
            on: true,
            ms,
            gain_db,
            pan,
            low_pass: 20000.0,
            high_pass: 20.0,
        }
    }
    fn only(taps: &[TapSettings]) -> DelaySettings {
        let mut s = DelaySettings::default();
        for (k, t) in s.taps.iter_mut().enumerate() {
            *t = taps.get(k).copied().unwrap_or(TapSettings { on: false, ..*t });
        }
        s
    }
    fn ready(s: DelaySettings) -> MultiTap {
        let mut d = MultiTap::new(48000.0);
        d.set(s);
        d.process(&mut [[0.0; 8]; 10]);
        d
    }

    #[test]
    fn taps_land_on_the_exact_frame() {
        let mut d = ready(DelaySettings {
            pre_ms: 10.0,
            ratio: 2.0,
            ..only(&[tap(100.0, 0.0, 0.0), tap(250.5, -20.0, 1.0)])
        });
        let mut x = vec![[0.0f32; 8]; 30000];
        x[0] = [1.0; 8];
        for part in x.chunks_mut(100) {
            d.process(part);
        }
        let (a, b) = (480 + 9600, 480 + 24048);
        assert!((x[a][0] - 1.0).abs() < 1e-5 && (x[a][1] - 1.0).abs() < 1e-5);
        assert!(x[b][0].abs() < 1e-5 && (x[b][1] - 0.1).abs() < 1e-5, "{:?}", x[b]);
        let rest: f32 = x
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != a && *i != b)
            .map(|(_, f)| f[0].abs() + f[1].abs())
            .sum();
        assert!(rest < 1e-3, "{rest}");
    }

    #[test]
    fn feedback_repeats_and_always_dies() {
        let mut d = ready(DelaySettings {
            feedback: 50.0,
            ..only(&[tap(100.0, 0.0, 0.0)])
        });
        let mut x = vec![[0.0f32; 8]; 20000];
        x[0] = [1.0; 8];
        d.process(&mut x);
        // The loop adds one frame.
        assert!(
            (x[4800][0] - 1.0).abs() < 1e-4 && (x[9601][0] - 0.5).abs() < 1e-4 && (x[14402][0] - 0.25).abs() < 1e-4
        );

        // The worst case: all taps at full level, the most feedback.
        let t = [tap(37.0, 12.0, 0.0); TAPS];
        let mut d = ready(DelaySettings {
            feedback: 95.0,
            ..only(&t)
        });
        let mut x = on_channels(&noise(1, 0.5, 48000), &[0, 1]);
        d.process(&mut x);
        let first = peak(&channel(&x, 0));
        let mut tail = vec![[0.0f32; 8]; 48000 * 8];
        d.process(&mut tail);
        assert!(peak(&channel(&tail[..4800], 0)) < first * 1.5);
        assert!(peak(&channel(&tail[48000 * 7..], 0)) < first * 1e-3);
    }

    #[test]
    fn it_sleeps_and_wakes() {
        let mut d = ready(only(&[tap(2000.0, 0.0, 0.0)]));
        let mut x = vec![[0.0f32; 8]; 48000 * 12];
        x[100] = [1.0; 8];
        x[48000 * 9] = [1.0; 8];
        for part in x.chunks_mut(480) {
            d.process(part);
        }
        assert!((x[100 + 96000][0] - 1.0).abs() < 1e-4);
        assert!((x[48000 * 11][0] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn changes_do_not_click() {
        let mut d = ready(only(&[tap(100.0, 0.0, 0.0)]));
        let mut x: Vec<Frame> = on_channels(&sine(200.0, 0.25, 48000.0, 96000), &[0, 1]);
        for (i, part) in x.chunks_mut(480).enumerate() {
            if i > 20 && i % 10 == 0 {
                let mut s = only(&[tap(100.0 + i as f32 * 3.3, 0.0, 0.0)]);
                s.on = i % 30 != 0;
                d.set(s);
            }
            d.process(part);
        }
        assert!(
            max_step(&channel(&x[9600..], 0)) < 0.012,
            "{}",
            max_step(&channel(&x[9600..], 0))
        );
    }

    #[test]
    fn notes() {
        assert_eq!(note_ms(120.0, 1, 4), 500.0);
        assert_eq!(note_ms(60.0, 3, 8), 1500.0);
    }
}
