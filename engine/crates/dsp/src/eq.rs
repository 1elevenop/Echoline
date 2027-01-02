//! Parametric EQ: up to 6 bands per channel, 7 filter types, and the 3-band tone control.

use crate::gain::ramp_frames;
use crate::{CHANNELS, Frame};
use std::f32::consts::FRAC_1_SQRT_2;
use std::f64::consts::TAU;

pub const BANDS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterType {
    Peak,
    LowPass,
    HighPass,
    LowShelf,
    HighShelf,
    Notch,
    BandPass,
}

impl FilterType {
    pub const ALL: [Self; 7] = [
        Self::Peak,
        Self::LowPass,
        Self::HighPass,
        Self::LowShelf,
        Self::HighShelf,
        Self::Notch,
        Self::BandPass,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub on: bool,
    pub kind: FilterType,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            on: false,
            kind: FilterType::Peak,
            freq: 1000.0,
            gain_db: 0.0,
            q: 1.0,
        }
    }
}

/// b0, b1, b2, a1, a2 with a0 = 1.
pub(crate) type Coefs = [f64; 5];
const PASS: Coefs = [1.0, 0.0, 0.0, 0.0, 0.0];

/// The filter formulas of Robert Bristow-Johnson's "Audio EQ Cookbook".
pub(crate) fn coefs(b: &Band, rate: f32) -> Coefs {
    use FilterType::*;
    let gain_only = matches!(b.kind, Peak | LowShelf | HighShelf);
    if !b.on || (gain_only && b.gain_db == 0.0) {
        return PASS;
    }
    let rate = f64::from(rate);
    let w = TAU * f64::from(b.freq).clamp(10.0, rate * 0.49) / rate;
    let (sin, cos) = w.sin_cos();
    let alpha = sin / (2.0 * f64::from(b.q).max(0.1));
    let a = 10f64.powf(f64::from(b.gain_db) / 40.0);
    let shelf = 2.0 * a.sqrt() * alpha;
    let (b0, b1, b2, a0, a1, a2) = match b.kind {
        Peak => (
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        ),
        LowPass => (
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        HighPass => (
            (1.0 + cos) / 2.0,
            -1.0 - cos,
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        LowShelf => (
            a * ((a + 1.0) - (a - 1.0) * cos + shelf),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
            a * ((a + 1.0) - (a - 1.0) * cos - shelf),
            (a + 1.0) + (a - 1.0) * cos + shelf,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos),
            (a + 1.0) + (a - 1.0) * cos - shelf,
        ),
        HighShelf => (
            a * ((a + 1.0) + (a - 1.0) * cos + shelf),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
            a * ((a + 1.0) + (a - 1.0) * cos - shelf),
            (a + 1.0) - (a - 1.0) * cos + shelf,
            2.0 * ((a - 1.0) - (a + 1.0) * cos),
            (a + 1.0) - (a - 1.0) * cos - shelf,
        ),
        Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
    };
    [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0]
}

/// Passes every frequency at the same level and turns the phase like a pair of 4th-order
/// Linkwitz-Riley filters at `freq` does together.
pub(crate) fn all_pass(freq: f32, rate: f32) -> Coefs {
    let b = Band {
        on: true,
        kind: FilterType::LowPass,
        freq,
        gain_db: 0.0,
        q: FRAC_1_SQRT_2,
    };
    let [.., a1, a2] = coefs(&b, rate);
    [a2, a1, 1.0, a1, a2]
}

/// The gain of a set of bands at one frequency, in dB (for the EQ graph and for tests).
pub fn response_db(bands: &[Band], freq: f32, rate: f32) -> f32 {
    let w = TAU * f64::from(freq) / f64::from(rate);
    let (s1, c1) = w.sin_cos();
    let (s2, c2) = (2.0 * w).sin_cos();
    let power: f64 = bands
        .iter()
        .map(|b| {
            let [b0, b1, b2, a1, a2] = coefs(b, rate);
            let n = (b0 + b1 * c1 + b2 * c2).powi(2) + (b1 * s1 + b2 * s2).powi(2);
            let d = (1.0 + a1 * c1 + a2 * c2).powi(2) + (a1 * s1 + a2 * s2).powi(2);
            n / d
        })
        .product();
    (10.0 * power.max(1e-20).log10()) as f32
}

/// One second-order filter on the first `L` channels, each with its own setting.
#[derive(Clone, PartialEq)]
struct Filter<const L: usize> {
    c: [[f64; L]; 5],
    s1: [f64; L],
    s2: [f64; L],
}

impl<const L: usize> Filter<L> {
    fn new() -> Self {
        Self {
            c: PASS.map(|x| [x; L]),
            s1: [0.0; L],
            s2: [0.0; L],
        }
    }

    #[inline(always)]
    fn tick(&mut self, x: &[f64; L]) -> [f64; L] {
        let mut y = [0.0; L];
        for l in 0..L {
            y[l] = self.c[0][l] * x[l] + self.s1[l];
            self.s1[l] = self.c[1][l] * x[l] - self.c[3][l] * y[l] + self.s2[l];
            self.s2[l] = self.c[2][l] * x[l] - self.c[4][l] * y[l];
        }
        y
    }

    /// A decaying filter must not end in denormal numbers: they are very slow on x86.
    fn flush(&mut self) {
        for l in 0..L {
            if self.s1[l].abs() < 1e-18 && self.s2[l].abs() < 1e-18 {
                self.s1[l] = 0.0;
                self.s2[l] = 0.0;
            }
        }
    }
}

/// A filter whose setting can change while it runs: the old and the new filter run side by side
/// and the output fades between them. Moving the coefficients instead clicks on big changes.
#[derive(Clone)]
pub(crate) struct Stage<const L: usize> {
    now: Filter<L>,
    to: Filter<L>,
    next: [[f64; L]; 5],
    left: u32,
    frames: u32,
}

impl<const L: usize> Stage<L> {
    pub(crate) fn new(rate: f32) -> Self {
        let f = Filter::new();
        Self {
            next: f.c,
            to: f.clone(),
            now: f,
            left: 0,
            frames: ramp_frames(rate).max(1),
        }
    }

    /// Takes effect at the next block, or after the running fade.
    pub(crate) fn set(&mut self, channel: usize, c: &Coefs) {
        for k in 0..5 {
            self.next[k][channel] = c[k];
        }
    }

    pub(crate) fn process(&mut self, block: &mut [Frame]) {
        if self.left == 0 && self.now.c != self.next {
            // The new filter starts empty. The old one's state would not fit it: a jump from
            // 40 Hz to 12 kHz then rings far above full scale.
            self.to = Filter {
                c: self.next,
                ..Filter::new()
            };
            self.left = self.frames;
        }
        let fade = (self.left as usize).min(block.len());
        let (changing, steady) = block.split_at_mut(fade);
        for f in changing {
            self.left -= 1;
            let k = f64::from(self.left) / f64::from(self.frames);
            let x = std::array::from_fn(|l| f64::from(f[l]));
            let (a, b) = (self.now.tick(&x), self.to.tick(&x));
            for l in 0..L {
                f[l] = (b[l] + k * (a[l] - b[l])) as f32;
            }
            if self.left == 0 {
                self.now = self.to.clone();
            }
        }
        if steady.is_empty() {
            return;
        }
        if self.now == Filter::new() {
            return; // off: bit-exact and free
        }
        for f in steady {
            let y = self.now.tick(&std::array::from_fn(|l| f64::from(f[l])));
            for l in 0..L {
                f[l] = y[l] as f32;
            }
        }
        self.now.flush();
    }
}

/// `L` channels with 6 bands each. Use `Eq<2>` for a stereo strip and `Eq<8>` for a bus.
pub struct Eq<const L: usize> {
    bands: [[Band; BANDS]; L],
    on: bool,
    stages: [Stage<L>; BANDS],
    rate: f32,
}

impl<const L: usize> Eq<L> {
    pub fn new(rate: f32) -> Self {
        const { assert!(L <= CHANNELS) };
        Self {
            bands: [[Band::default(); BANDS]; L],
            on: false,
            stages: std::array::from_fn(|_| Stage::new(rate)),
            rate,
        }
    }

    pub fn band(&self, channel: usize, band: usize) -> Band {
        self.bands[channel][band]
    }

    pub fn set_band(&mut self, channel: usize, band: usize, b: Band) {
        if self.bands[channel][band] != b {
            self.bands[channel][band] = b;
            self.update(channel, band);
        }
    }

    pub fn set_on(&mut self, on: bool) {
        if self.on != on {
            self.on = on;
            for c in 0..L {
                for k in 0..BANDS {
                    self.update(c, k);
                }
            }
        }
    }

    fn update(&mut self, channel: usize, band: usize) {
        let c = if self.on {
            coefs(&self.bands[channel][band], self.rate)
        } else {
            PASS
        };
        self.stages[band].set(channel, &c);
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        for s in &mut self.stages {
            s.process(block);
        }
    }
}

/// Bass, middle and treble, ±12 dB, the same on all channels.
pub struct ToneControl {
    stages: [Stage<CHANNELS>; 3],
    gains: [f32; 3],
    rate: f32,
}

impl ToneControl {
    pub fn new(rate: f32) -> Self {
        Self {
            stages: std::array::from_fn(|_| Stage::new(rate)),
            gains: [0.0; 3],
            rate,
        }
    }

    pub fn band(gain_db: f32, which: usize) -> Band {
        let (kind, freq, q) = [
            (FilterType::LowShelf, 200.0, FRAC_1_SQRT_2),
            (FilterType::Peak, 1200.0, 0.5),
            (FilterType::HighShelf, 5000.0, FRAC_1_SQRT_2),
        ][which];
        Band {
            on: true,
            kind,
            freq,
            gain_db,
            q,
        }
    }

    pub fn set(&mut self, which: usize, gain_db: f32) {
        if self.gains[which] != gain_db {
            self.gains[which] = gain_db;
            let c = coefs(&Self::band(gain_db, which), self.rate);
            for ch in 0..CHANNELS {
                self.stages[which].set(ch, &c);
            }
        }
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        for s in &mut self.stages {
            s.process(block);
        }
    }
}

/// A band-pass on one signal, for the gate's detector.
pub(crate) struct MonoBandPass {
    stage: Stage<1>,
    freq: f32,
    rate: f32,
}

impl MonoBandPass {
    pub fn new(rate: f32) -> Self {
        Self {
            stage: Stage::new(rate),
            freq: 0.0,
            rate,
        }
    }

    /// 0 = off (the signal passes unchanged). The band is 1.5 octaves wide.
    pub fn set(&mut self, freq: f32) {
        if self.freq != freq {
            self.freq = freq;
            // Q of a 1.5-octave band: sqrt(2^1.5) / (2^1.5 - 1).
            let b = Band {
                on: freq > 0.0,
                kind: FilterType::BandPass,
                freq,
                gain_db: 0.0,
                q: 0.92,
            };
            self.stage.set(0, &coefs(&b, self.rate));
        }
    }

    pub fn process(&mut self, x: f32) -> f32 {
        let mut f = [[0.0; CHANNELS]];
        f[0][0] = x;
        self.stage.process(&mut f);
        f[0][0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FilterType::*;
    use echoline_testkit::*;

    const RATE: f32 = 48000.0;

    /// Gain of the real filter at one frequency, measured with a sine.
    fn measured(eq: &mut Eq<2>, freq: f64) -> f64 {
        let mut x = on_channels(&sine(freq, 0.25, f64::from(RATE), 48000), &[0, 1]);
        eq.process(&mut x);
        db(tone(&channel(&x[24000..], 1), freq, f64::from(RATE)) / 0.25)
    }

    #[test]
    fn every_filter_type_matches_its_curve() {
        for kind in FilterType::ALL {
            let b = Band {
                on: true,
                kind,
                freq: 1000.0,
                gain_db: 9.0,
                q: 2.0,
            };
            for f in [100.0, 500.0, 1100.0, 3000.0, 15000.0] {
                let mut eq = Eq::<2>::new(RATE);
                eq.set_on(true);
                eq.set_band(1, 3, b);
                let (m, want) = (measured(&mut eq, f), f64::from(response_db(&[b], f as f32, RATE)));
                assert!(
                    (m - want).abs() < 0.05,
                    "{kind:?} at {f} Hz: {m:.2} dB, expected {want:.2} dB"
                );
            }
        }
    }

    #[test]
    fn curves_have_the_right_shape() {
        let r = |kind, gain_db, q, f| {
            response_db(
                &[Band {
                    on: true,
                    kind,
                    freq: 1000.0,
                    gain_db,
                    q,
                }],
                f,
                RATE,
            )
        };
        assert!((r(Peak, -36.0, 1.0, 1000.0) + 36.0).abs() < 0.01);
        assert!((r(Peak, 18.0, 1.0, 1000.0) - 18.0).abs() < 0.01);
        assert!((r(LowPass, 0.0, FRAC_1_SQRT_2, 1000.0) + 3.01).abs() < 0.02);
        assert!((r(HighPass, 0.0, FRAC_1_SQRT_2, 1000.0) + 3.01).abs() < 0.02);
        assert!((r(LowShelf, 6.0, FRAC_1_SQRT_2, 20.0) - 6.0).abs() < 0.05);
        assert!((r(HighShelf, 6.0, FRAC_1_SQRT_2, 20000.0) - 6.0).abs() < 0.05);
        assert!(r(Notch, 0.0, 1.0, 1000.0) < -80.0);
        assert!(r(BandPass, 0.0, 1.0, 1000.0).abs() < 0.01);
        assert!(r(BandPass, 0.0, 1.0, 100.0) < -15.0);
    }

    #[test]
    fn off_is_bit_exact() {
        let mut eq = Eq::<8>::new(RATE);
        eq.set_band(
            0,
            0,
            Band {
                on: true,
                gain_db: 12.0,
                ..Band::default()
            },
        );
        let x = on_channels(&noise(3, 0.5, 5000), &[0, 1, 7]);
        let mut y = x.clone();
        eq.process(&mut y);
        assert!(x == y);
    }

    #[test]
    fn a_big_change_does_not_click_or_blow_up() {
        let mut eq = Eq::<2>::new(RATE);
        eq.set_on(true);
        let mut x = on_channels(&sine(100.0, 0.5, f64::from(RATE), 96000), &[0]);
        for (i, part) in x.chunks_mut(64).enumerate() {
            if i % 10 == 0 {
                let kind = FilterType::ALL[(i / 10) % 5];
                let freq = if i % 20 == 0 { 40.0 } else { 12000.0 };
                eq.set_band(
                    0,
                    0,
                    Band {
                        on: true,
                        kind,
                        freq,
                        gain_db: 6.0,
                        q: 0.7,
                    },
                );
            }
            eq.process(part);
        }
        let y = channel(&x, 0);
        assert!(peak(&y) < 4.0, "peak {}", peak(&y));
        // The sine itself moves 0.0065 per frame.
        assert!(max_step(&y) < 0.03, "step {}", max_step(&y));
    }

    #[test]
    fn dragging_a_band_is_smooth() {
        let mut eq = Eq::<2>::new(RATE);
        eq.set_on(true);
        let mut x = on_channels(&sine(300.0, 0.25, f64::from(RATE), 48000), &[0]);
        for (i, part) in x.chunks_mut(64).enumerate() {
            eq.set_band(
                0,
                0,
                Band {
                    on: true,
                    freq: 100.0 + i as f32,
                    gain_db: 12.0,
                    ..Band::default()
                },
            );
            eq.process(part);
        }
        // At +12 dB the sine moves 0.039 per frame.
        assert!(max_step(&channel(&x, 0)) < 0.05, "step {}", max_step(&channel(&x, 0)));
    }

    #[test]
    fn low_frequencies_stay_clean_at_192_khz() {
        let rate = 192_000.0;
        let mut eq = Eq::<2>::new(rate);
        eq.set_on(true);
        eq.set_band(
            0,
            0,
            Band {
                on: true,
                kind: Peak,
                freq: 30.0,
                gain_db: 12.0,
                q: 4.0,
            },
        );
        let mut x = on_channels(&sine(1000.0, 0.5, f64::from(rate), 384_000), &[0]);
        eq.process(&mut x);
        let noise = db(residual(&channel(&x[192_000..], 0), 1000.0, f64::from(rate)));
        assert!(noise < -120.0, "noise {noise:.1} dB");
    }

    #[test]
    fn tone_control() {
        let mut t = ToneControl::new(RATE);
        t.set(0, 12.0);
        t.set(2, -12.0);
        for (f, want) in [(30.0, 12.0), (15000.0, -12.0)] {
            let mut x = on_channels(&sine(f, 0.1, f64::from(RATE), 48000), &[5]);
            t.process(&mut x);
            let g = db(tone(&channel(&x[24000..], 5), f, f64::from(RATE)) / 0.1);
            assert!((g - want).abs() < 0.6, "{f} Hz: {g:.2} dB");
        }
    }
}
