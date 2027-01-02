//! 5-band compressor and limiter.
//!
//! The bands are split with 4th-order Linkwitz-Riley filters. Each lower band also passes the
//! all-pass filters of the splits above it. Then all bands have the same phase, and together they
//! give back the signal at its original level.

use crate::dynamics::{CompSettings, Compressor, Limiter};
use crate::eq::{Band, FilterType, Stage, all_pass, coefs};
use crate::gain::{Ramp, db_to_gain};
use crate::{CHANNELS, Frame};
use std::f32::consts::FRAC_1_SQRT_2;

pub const BANDS: usize = 5;
const SPLITS: usize = BANDS - 1;
const BLOCK: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandSettings {
    pub on: bool,
    pub comp: CompSettings,
    /// 0 = no limiting.
    pub limit_db: f32,
    /// 0 slow .. 10 fast. Faster is louder and distorts more.
    pub speed: f32,
    pub solo: bool,
    pub mute: bool,
}

impl Default for BandSettings {
    fn default() -> Self {
        let comp = CompSettings {
            ratio: 2.0,
            threshold_db: -24.0,
            ..Default::default()
        };
        Self {
            on: true,
            comp,
            limit_db: 0.0,
            speed: 5.0,
            solo: false,
            mute: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MultibandSettings {
    pub on: bool,
    pub gain_db: f32,
    pub make_up: bool,
    /// Band borders in Hz. The effect keeps them in rising order.
    pub cross: [f32; SPLITS],
    pub bands: [BandSettings; BANDS],
}

impl Default for MultibandSettings {
    fn default() -> Self {
        Self {
            on: true,
            gain_db: 0.0,
            make_up: false,
            cross: [100.0, 500.0, 2000.0, 7000.0],
            bands: [BandSettings::default(); BANDS],
        }
    }
}

struct Split {
    low: [Stage<2>; 2],
    high: [Stage<2>; 2],
    /// For the bands below: one all-pass each.
    turn: Vec<Stage<2>>,
}

pub struct Multiband {
    s: MultibandSettings,
    rate: f32,
    splits: [Split; SPLITS],
    comps: [Compressor; BANDS],
    limiters: [Limiter; BANDS],
    levels: [Ramp; BANDS],
    out: Ramp,
    work: Box<[[Frame; BLOCK]; BANDS]>,
}

impl Multiband {
    pub fn new(rate: f32) -> Self {
        let mut m = Self {
            s: MultibandSettings::default(),
            rate,
            splits: std::array::from_fn(|k| Split {
                low: std::array::from_fn(|_| Stage::new(rate)),
                high: std::array::from_fn(|_| Stage::new(rate)),
                turn: vec![Stage::new(rate); k],
            }),
            comps: std::array::from_fn(|_| Compressor::new(rate)),
            limiters: std::array::from_fn(|_| Limiter::new(rate)),
            levels: [Ramp::new(1.0, rate); BANDS],
            out: Ramp::new(0.0, rate),
            work: Box::new([[[0.0; CHANNELS]; BLOCK]; BANDS]),
        };
        m.set(MultibandSettings::default());
        m
    }

    pub fn settings(&self) -> MultibandSettings {
        self.s
    }

    /// How much band `k` is turned down now, in dB.
    pub fn reduction_db(&self, k: usize) -> f32 {
        self.comps[k].reduction_db()
    }

    pub fn set(&mut self, s: MultibandSettings) {
        self.s = s;
        self.out.set(if s.on { db_to_gain(s.gain_db) } else { 0.0 });
        let mut below = 20.0;
        for (split, &f) in self.splits.iter_mut().zip(&s.cross) {
            // At least a quarter octave apart, and below half the sample rate.
            let freq = f.max(below * 1.19).min(self.rate * 0.45);
            below = freq;
            let filter = |kind| {
                coefs(
                    &Band {
                        on: true,
                        kind,
                        freq,
                        gain_db: 0.0,
                        q: FRAC_1_SQRT_2,
                    },
                    self.rate,
                )
            };
            let (low, high) = (filter(FilterType::LowPass), filter(FilterType::HighPass));
            let turn = all_pass(freq, self.rate);
            for c in 0..2 {
                split.low.iter_mut().for_each(|x| x.set(c, &low));
                split.high.iter_mut().for_each(|x| x.set(c, &high));
                split.turn.iter_mut().for_each(|x| x.set(c, &turn));
            }
        }
        let solo = s.bands.iter().any(|b| b.solo);
        for (k, b) in s.bands.iter().enumerate() {
            let neutral = CompSettings::default();
            self.comps[k].set(if b.on {
                CompSettings {
                    make_up: s.make_up,
                    ..b.comp
                }
            } else {
                neutral
            });
            self.limiters[k].set_limit((b.on && b.limit_db < 0.0).then_some(b.limit_db));
            // 400 ms at 0, 50 ms at 5, 6 ms at 10.
            self.limiters[k].set_release(400.0 * 0.66f32.powf(b.speed), self.rate);
            self.levels[k].set(f32::from(u8::from(!b.mute && (!solo || b.solo))));
        }
    }

    /// Works on channels 0 and 1; the output has no dry part.
    pub fn process(&mut self, block: &mut [Frame]) {
        if self.out.is_off() {
            block.fill([0.0; CHANNELS]);
            return;
        }
        for part in block.chunks_mut(BLOCK) {
            let n = part.len();
            // `part` holds what is still above all splits done so far.
            for (k, split) in self.splits.iter_mut().enumerate() {
                let (done, rest) = self.work.split_at_mut(k);
                let low = &mut rest[0][..n];
                low.copy_from_slice(part);
                split.low.iter_mut().for_each(|x| x.process(low));
                split.high.iter_mut().for_each(|x| x.process(part));
                for (x, band) in split.turn.iter_mut().zip(done) {
                    x.process(&mut band[..n]);
                }
            }
            self.work[SPLITS][..n].copy_from_slice(part);
            part.fill([0.0; CHANNELS]);
            for k in 0..BANDS {
                let band = &mut self.work[k][..n];
                for f in band.iter_mut() {
                    f[2..].fill(0.0);
                }
                self.comps[k].process(band);
                self.limiters[k].process(band);
                self.levels[k].mix_into(band, part);
            }
            self.out.apply(part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, *};
    use echoline_testkit::{channel, db, max_step, on_channels, sine, tone};

    fn neutral() -> MultibandSettings {
        let mut s = MultibandSettings::default();
        for b in &mut s.bands {
            b.on = false;
        }
        s
    }

    fn level(s: MultibandSettings, f: f64, amp: f64) -> f64 {
        let mut m = Multiband::new(48000.0);
        m.set(s);
        let mut x = on_channels(&sine(f, amp, 48000.0, 48000), &[0, 1]);
        m.process(&mut x);
        db(tone(&channel(&x[24000..], 1), f, 48000.0) / amp)
    }

    #[test]
    fn the_bands_add_up_to_a_flat_signal() {
        for f in [30.0, 100.0, 220.0, 500.0, 1000.0, 2000.0, 3700.0, 7000.0, 15000.0] {
            let l = level(neutral(), f, 0.25);
            assert!(l.abs() < 0.02, "{f} Hz: {l:.3} dB");
        }
    }

    #[test]
    fn borders_in_the_wrong_order_are_safe() {
        let mut s = neutral();
        s.cross = [20000.0, 20.0, 20.0, 5000.0];
        for f in [50.0, 5000.0, 18000.0] {
            assert!(level(s, f, 0.25).abs() < 0.05);
        }
    }

    #[test]
    fn solo_mute_and_one_band_compression() {
        let mut s = neutral();
        s.bands[2].solo = true;
        // One octave from both borders: each filter takes 1 / (1 + 2^-4), so 0.53 dB.
        assert!((level(s, 1000.0, 0.25) + 1.05).abs() < 0.1);
        assert!(level(s, 50.0, 0.25) < -60.0);
        let mut s = neutral();
        s.bands[0].mute = true;
        assert!(level(s, 30.0, 0.25) < -35.0);
        let mut s = neutral();
        s.bands[0].on = true;
        s.bands[0].comp = CompSettings {
            ratio: 8.0,
            threshold_db: -30.0,
            knee: 0.0,
            release_ms: 1000.0,
            ..Default::default()
        };
        // -10 dB in, 20 dB over the threshold: 17.5 dB down. 20 Hz, because closer to the border
        // the next band lets some of the tone pass.
        let amp = f64::from(db_to_gain(-10.0));
        assert!((level(s, 20.0, amp) + 17.5).abs() < 1.0, "{}", level(s, 20.0, amp));
        assert!(level(s, 3000.0, amp).abs() < 0.1);
    }

    #[test]
    fn changes_do_not_click() {
        let mut m = Multiband::new(48000.0);
        let mut x: Vec<Frame> = on_channels(&sine(300.0, 0.25, 48000.0, 96000), &[0, 1]);
        for (i, part) in x.chunks_mut(480).enumerate() {
            let mut s = m.settings();
            match i % 25 {
                5 => s.cross[1] = if s.cross[1] > 400.0 { 250.0 } else { 900.0 },
                10 => s.bands[1].mute = !s.bands[1].mute,
                15 => s.on = !s.on,
                20 => s.bands[1].on = !s.bands[1].on,
                _ => continue_with(&mut m, part),
            }
            if i % 5 == 0 && i % 25 != 0 {
                m.set(s);
                m.process(part);
            }
        }
        // The sine moves 0.01 per frame.
        assert!(max_step(&channel(&x, 0)) < 0.03, "{}", max_step(&channel(&x, 0)));
    }

    fn continue_with(m: &mut Multiband, part: &mut [Frame]) {
        m.process(part);
    }
}
