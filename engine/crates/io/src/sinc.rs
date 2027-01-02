//! Windowed-sinc interpolation: the value of a signal between two samples.

use echoline_dsp::{CHANNELS, Frame};
use std::f64::consts::PI;

const PHASES: usize = 512;
const BASE_TAPS: usize = 64;
/// Kaiser window: about 90 dB of rejection.
const BETA: f64 = 9.0;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-17 {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

pub struct Sinc {
    taps: usize,
    /// `PHASES + 1` filters of `taps` values, for positions 0..=1 between two samples.
    table: Vec<f32>,
    /// The last `taps` frames, stored twice so that they are always in one piece.
    history: Vec<Frame>,
    at: usize,
}

impl Sinc {
    /// `ratio` = input rate / output rate. Above 1 the filter also removes what the output
    /// rate cannot carry.
    pub fn new(ratio: f64) -> Self {
        let down = ratio.max(1.0);
        let taps = (BASE_TAPS as f64 * down).ceil() as usize / 2 * 2;
        // The band edge sits below half the lower rate, so the slope ends there: flat to 0.41
        // of the rate (19.7 kHz at 48 kHz).
        let cutoff = (1.0 - 5.8 / BASE_TAPS as f64) / down;
        let half = taps as f64 / 2.0;
        let mut table = Vec::with_capacity((PHASES + 1) * taps);
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    // Distance of input sample `i` from the wanted position.
                    let x = i as f64 - (half - 1.0) - frac;
                    let w = 1.0 - (x / half).powi(2);
                    let window = if w > 0.0 { bessel_i0(BETA * w.sqrt()) } else { 0.0 };
                    let sinc = if x == 0.0 {
                        1.0
                    } else {
                        (PI * cutoff * x).sin() / (PI * cutoff * x)
                    };
                    sinc * window
                })
                .collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|v| (v / sum) as f32));
        }
        Self {
            taps,
            table,
            history: vec![[0.0; CHANNELS]; taps * 2],
            at: 0,
        }
    }

    /// Delay from input to output, in input frames.
    pub fn latency(&self) -> f64 {
        self.taps as f64 / 2.0
    }

    pub fn clear(&mut self) {
        self.history.fill([0.0; CHANNELS]);
    }

    pub fn push(&mut self, f: Frame) {
        self.history[self.at] = f;
        self.history[self.at + self.taps] = f;
        self.at = if self.at + 1 == self.taps { 0 } else { self.at + 1 };
    }

    /// The signal at `frac` (0..1) after the middle of the stored frames.
    pub fn at(&self, frac: f64) -> Frame {
        let p = frac * PHASES as f64;
        let k = (p as usize).min(PHASES - 1);
        let mix = (p - k as f64) as f32;
        let a = &self.table[k * self.taps..][..self.taps];
        let b = &self.table[(k + 1) * self.taps..][..self.taps];
        let x = &self.history[self.at..][..self.taps];
        let mut out = [0.0; CHANNELS];
        for i in 0..self.taps {
            let g = a[i] + mix * (b[i] - a[i]);
            for c in 0..CHANNELS {
                out[c] += g * x[i][c];
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_testkit::{channel, db, on_channels, residual, rms, sine, tone};

    fn convert(x: &[Frame], ratio: f64) -> Vec<Frame> {
        let mut s = Sinc::new(ratio);
        let (mut out, mut pos) = (vec![], 0.0);
        for f in x {
            s.push(*f);
            while pos < 1.0 {
                out.push(s.at(pos));
                pos += ratio;
            }
            pos -= 1.0;
        }
        out
    }

    #[test]
    fn converts_between_rates_cleanly() {
        for (from, to) in [
            (48000.0, 48000.0),
            (44100.0, 48000.0),
            (48000.0, 44100.0),
            (96000.0, 48000.0),
            (48000.0, 192_000.0),
        ] {
            for f in [100.0, 1000.0, 10000.0, 17000.0] {
                let x = on_channels(&sine(f, 0.5, from, from as usize), &[0, 7]);
                let y = convert(&x, from / to);
                let y = channel(&y[y.len() / 4..y.len() * 3 / 4], 7);
                let level = db(tone(&y, f, to) / 0.5);
                let dirt = db(residual(&y, f, to) / 0.5);
                assert!(level.abs() < 0.05, "{from} to {to}, {f} Hz: level {level:.3} dB");
                assert!(dirt < -85.0, "{from} to {to}, {f} Hz: noise {dirt:.1} dB");
            }
        }
    }

    #[test]
    fn removes_what_the_lower_rate_cannot_carry() {
        let x = on_channels(&sine(26000.0, 0.5, 96000.0, 96000), &[0]);
        let y = convert(&x, 2.0);
        assert!(db(rms(&channel(&y[1000..47000], 0)) / 0.5) < -80.0);
    }
}
