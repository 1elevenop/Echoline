//! Reverb: early reflections, then 8 delay lines that feed each other (a feedback delay network).
//!
//! The lines are mixed by a matrix that keeps the energy, and each line loses a little per round.
//! The loss is computed from the wanted reverb time, so the time is exact and the sound can never
//! grow by itself.

use crate::eq::{Band, Eq, FilterType};
use crate::gain::{ChannelDelay, Ramp, Sleep, fader_to_gain};
use crate::{CHANNELS, Frame};
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

const LINES: usize = 8;
const DIFFUSERS: usize = 4;
const REFLECTIONS: usize = 7;
pub const MAX_PRE_MS: f32 = 1000.0;

pub const TYPES: [&str; 10] = [
    "Booth",
    "Room",
    "Studio",
    "Chamber",
    "Plate",
    "Club",
    "Stage",
    "Hall",
    "Arena",
    "Cathedral",
];
pub const SIZES: [&str; 3] = ["Small", "Medium", "Large"];
pub const PRESETS: usize = TYPES.len() * SIZES.len();

/// The character of one reverb type. First values; step 15.2 tunes them by ear.
struct Character {
    /// Reverb time in seconds, medium size.
    time: f32,
    /// Average way between two walls in ms, medium size.
    size: f32,
    /// How long high tones last, compared with low ones.
    bright: f32,
    /// Level of the early reflections.
    early: f32,
}

const fn character(time: f32, size: f32, bright: f32, early: f32) -> Character {
    Character {
        time,
        size,
        bright,
        early,
    }
}

const CHARACTERS: [Character; TYPES.len()] = [
    character(0.25, 9.0, 0.5, 0.8),
    character(0.5, 16.0, 0.5, 0.8),
    character(0.7, 20.0, 0.65, 0.6),
    character(1.2, 24.0, 0.6, 0.5),
    character(1.6, 18.0, 0.9, 0.0),
    character(1.0, 30.0, 0.4, 0.7),
    character(1.4, 36.0, 0.55, 0.7),
    character(2.2, 46.0, 0.5, 0.5),
    character(3.2, 62.0, 0.4, 0.6),
    character(5.0, 74.0, 0.35, 0.3),
];

/// Time and size factors of the three sizes.
const SCALES: [(f32, f32); 3] = [(0.65, 0.75), (1.0, 1.0), (1.5, 1.3)];

/// Preset name, such as "Hall Large".
pub fn preset_name(preset: usize) -> String {
    format!("{} {}", TYPES[preset / 3], SIZES[preset % 3])
}

/// The reverb time of a preset in seconds, before the decay control.
pub fn preset_time(preset: usize) -> f32 {
    CHARACTERS[preset / 3].time * SCALES[preset % 3].0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReverbSettings {
    pub on: bool,
    pub preset: usize,
    pub dry_db: f32,
    pub wet_db: f32,
    pub pre_ms: f32,
    /// 0..10; 5 = as in the preset.
    pub early: f32,
    /// 0.5..2 x the preset's time.
    pub decay: f32,
    /// Low shelf, middle, high shelf: frequency, gain, Q.
    pub eq: [(f32, f32, f32); 3],
}

impl Default for ReverbSettings {
    fn default() -> Self {
        Self {
            on: true,
            preset: 22, // Hall Medium
            dry_db: -60.0,
            wet_db: 0.0,
            pre_ms: 0.0,
            early: 5.0,
            decay: 1.0,
            eq: [
                (150.0, 0.0, FRAC_1_SQRT_2),
                (1000.0, 0.0, 1.0),
                (6000.0, 0.0, FRAC_1_SQRT_2),
            ],
        }
    }
}

/// A ring buffer with room for the largest preset.
struct Line {
    data: Vec<f32>,
    at: usize,
}

impl Line {
    fn new(len: usize) -> Self {
        Self {
            data: vec![0.0; len.max(4)],
            at: 0,
        }
    }
    /// The value written `d` pushes ago (1 = the last one).
    #[inline]
    fn get(&self, d: usize) -> f32 {
        let len = self.data.len();
        self.data[if self.at >= d { self.at - d } else { self.at + len - d }]
    }
    #[inline]
    fn push(&mut self, x: f32) {
        self.data[self.at] = x;
        self.at = if self.at + 1 == self.data.len() { 0 } else { self.at + 1 };
    }
}

/// Lengths relative to the average; no simple ratios, so the echoes do not line up.
const SPREAD: [f32; LINES] = [0.613, 0.719, 0.823, 0.937, 1.051, 1.163, 1.283, 1.409];
const DIFFUSER_MS: [f32; DIFFUSERS] = [4.77, 3.59, 12.73, 9.31];
/// Time (relative to the size) and level of the early reflections, left; the right side is a
/// little later.
const REFLECTION: [(f32, f32); REFLECTIONS] = [
    (0.21, 0.84),
    (0.37, -0.71),
    (0.52, 0.62),
    (0.79, -0.53),
    (1.03, 0.45),
    (1.36, -0.37),
    (1.71, 0.30),
];

pub struct Reverb {
    s: ReverbSettings,
    rate: f32,
    pre: ChannelDelay,
    input: Ramp,
    dry: Ramp,
    wet: Ramp,
    early: Ramp,
    diffusers: [[Line; DIFFUSERS]; 2],
    diffuser_len: [[usize; DIFFUSERS]; 2],
    reflections: [Line; 2],
    reflection_at: [[usize; REFLECTIONS]; 2],
    lines: [Line; LINES],
    len: [f32; LINES],
    damp_state: [f32; LINES],
    gain: [f32; LINES],
    damp: [f32; LINES],
    /// Reverb time now; moves slowly to the wanted one.
    time: f32,
    /// Slowly moving line lengths take the metallic ring out of the tail.
    wobble: [f32; 2],
    turn: [f32; 2],
    depth: f32,
    /// Preset in use. A new one waits until the old sound has faded out.
    active: usize,
    swap: Ramp,
    eq: Eq<2>,
    sleep: Sleep,
}

impl Reverb {
    pub fn new(rate: f32) -> Self {
        let frames = |ms: f32| (ms * 0.001 * rate).ceil() as usize + 4;
        let biggest = CHARACTERS.iter().fold(0.0f32, |m, c| m.max(c.size)) * SCALES[2].1;
        let depth = 0.12 * 0.001 * rate;
        let s = ReverbSettings::default();
        let (sin, cos) = (TAU * 0.7 / rate).sin_cos();
        let mut r = Self {
            s,
            rate,
            pre: ChannelDelay::new(MAX_PRE_MS * 0.001, rate),
            input: Ramp::new(0.0, rate),
            dry: Ramp::new(0.0, rate),
            wet: Ramp::new(0.0, rate),
            early: Ramp::new(0.0, rate),
            diffusers: std::array::from_fn(|_| std::array::from_fn(|k| Line::new(frames(DIFFUSER_MS[k] * 1.1)))),
            diffuser_len: std::array::from_fn(|c| {
                std::array::from_fn(|k| (DIFFUSER_MS[k] * (1.0 + 0.07 * c as f32) * 0.001 * rate) as usize)
            }),
            reflections: std::array::from_fn(|_| Line::new(frames(biggest * 1.8))),
            reflection_at: [[1; REFLECTIONS]; 2],
            lines: std::array::from_fn(|k| Line::new(frames(biggest * SPREAD[k]) + depth as usize + 4)),
            len: [100.0; LINES],
            damp_state: [0.0; LINES],
            gain: [0.0; LINES],
            damp: [0.0; LINES],
            time: 1.0,
            wobble: [1.0, 0.0],
            turn: [cos, sin],
            depth,
            active: s.preset,
            swap: Ramp::new(1.0, rate),
            eq: Eq::new(rate),
            sleep: Sleep::new(((MAX_PRE_MS * 0.001 + 0.5) * rate) as usize),
        };
        r.eq.set_on(true);
        r.set(s);
        r.load();
        r.time = r.wanted_time();
        r.losses();
        r
    }

    pub fn settings(&self) -> ReverbSettings {
        self.s
    }

    pub fn set(&mut self, s: ReverbSettings) {
        self.s = s;
        let level = f32::from(u8::from(s.on));
        self.input.set(level);
        self.dry.set(level * fader_to_gain(s.dry_db));
        self.wet.set(level * fader_to_gain(s.wet_db));
        for c in 0..2 {
            self.pre.set(c, (s.pre_ms * 0.001 * self.rate).round() as usize);
        }
        for (k, kind) in [FilterType::LowShelf, FilterType::Peak, FilterType::HighShelf]
            .into_iter()
            .enumerate()
        {
            let (freq, gain_db, q) = s.eq[k];
            for c in 0..2 {
                self.eq.set_band(
                    c,
                    k,
                    Band {
                        on: true,
                        kind,
                        freq,
                        gain_db,
                        q,
                    },
                );
            }
        }
    }

    fn wanted_time(&self) -> f32 {
        preset_time(self.active) * self.s.decay
    }

    /// Takes over the lengths of the active preset.
    fn load(&mut self) {
        let size = CHARACTERS[self.active / 3].size * SCALES[self.active % 3].1;
        for k in 0..LINES {
            self.len[k] = (size * SPREAD[k] * 0.001 * self.rate).round();
        }
        for c in 0..2 {
            for k in 0..REFLECTIONS {
                let ms = size * REFLECTION[k].0 * (1.0 + 0.043 * c as f32);
                self.reflection_at[c][k] = ((ms * 0.001 * self.rate) as usize).max(1);
            }
        }
    }

    /// The loss per round of each line, from the reverb time (-60 dB) and the brightness.
    fn losses(&mut self) {
        let bright = CHARACTERS[self.active / 3].bright;
        for k in 0..LINES {
            let per_time = |t: f32| 10f32.powf(-3.0 * self.len[k] / (t * self.rate));
            let (low, high) = (per_time(self.time), per_time(self.time * bright));
            let r = high / low;
            self.gain[k] = low;
            // One-pole low pass with gain 1 for low and r for the highest tones.
            self.damp[k] = (1.0 - r) / (1.0 + r);
        }
    }

    /// Works on channels 0 and 1.
    pub fn process(&mut self, block: &mut [Frame]) {
        if self.sleep.sleeps(block) {
            // Silent: new settings apply at once, or they would fade in under the next sound.
            if self.active != self.s.preset {
                self.active = self.s.preset;
                self.load();
            }
            self.time = self.wanted_time();
            self.pre.finish();
            self.swap = self.swap.restarted(1.0);
            for r in [&mut self.input, &mut self.dry, &mut self.wet] {
                r.finish();
            }
            block.fill([0.0; CHANNELS]);
            return;
        }
        if self.active != self.s.preset {
            if self.swap.is_off() {
                self.active = self.s.preset;
                self.load();
                self.time = self.wanted_time();
                self.damp_state = [0.0; LINES];
                for l in self.lines.iter_mut().chain(&mut self.reflections) {
                    l.data.fill(0.0);
                }
            } else {
                self.swap.set(0.0);
            }
        }
        if self.active == self.s.preset {
            self.swap.set(1.0);
        }
        // The decay control glides, in about 50 ms.
        let glide = (block.len() as f32 / (0.05 * self.rate)).min(1.0);
        self.time += glide * (self.wanted_time() - self.time);
        self.losses();
        self.early.set(CHARACTERS[self.active / 3].early * self.s.early * 0.2);

        let mut loudest = 0.0f32;
        // `pre` must see the input, but the dry signal is needed at the end: keep it in channels 2 and 3.
        for f in block.iter_mut() {
            let on = self.input.advance();
            f[2] = f[0];
            f[3] = f[1];
            f[0] *= on;
            f[1] *= on;
        }
        self.pre.process(block);
        for f in block.iter_mut() {
            let early = self.early.advance();
            let mut out = [0.0f32; 2];
            let mut x = [f[0], f[1]];
            for c in 0..2 {
                let line = &mut self.reflections[c];
                line.push(x[c]);
                for k in 0..REFLECTIONS {
                    out[c] += early * REFLECTION[k].1 * line.get(self.reflection_at[c][k]);
                }
                for k in 0..DIFFUSERS {
                    let l = &mut self.diffusers[c][k];
                    let old = l.get(self.diffuser_len[c][k]);
                    let new = x[c] + 0.6 * old;
                    x[c] = old - 0.6 * new;
                    l.push(new);
                }
            }

            let [cos, sin] = self.wobble;
            self.wobble = [
                cos * self.turn[0] - sin * self.turn[1],
                cos * self.turn[1] + sin * self.turn[0],
            ];
            let mut y = [0.0f32; LINES];
            for k in 0..LINES {
                // Four phases of the slow movement; reading between two samples.
                let w = [cos, sin, -cos, -sin][k % 4];
                let d = self.len[k] + self.depth * (1.0 + w) * 0.5;
                let whole = d as usize;
                let part = d - whole as f32;
                let v = self.lines[k].get(whole) * (1.0 - part) + self.lines[k].get(whole + 1) * part;
                self.damp_state[k] = v + self.damp[k] * (self.damp_state[k] - v);
                y[k] = self.damp_state[k] * self.gain[k];
            }
            // Householder matrix: every line gets all the others, and the energy stays the same.
            let sum = y.iter().sum::<f32>() * (2.0 / LINES as f32);
            for k in 0..LINES {
                self.lines[k].push(y[k] - sum + x[k % 2] * 0.35);
                out[k % 2] += y[k] * if k % 4 < 2 { 0.6 } else { -0.6 };
            }
            loudest = loudest.max(out[0].abs()).max(out[1].abs());
            let swap = self.swap.advance();
            f[0] = out[0] * swap;
            f[1] = out[1] * swap;
        }
        // Rounding must not let the slow movement grow or die.
        let size = (self.wobble[0].powi(2) + self.wobble[1].powi(2)).sqrt();
        self.wobble = self.wobble.map(|v| v / size);
        self.eq.process(block);
        for f in block.iter_mut() {
            let (dry, wet) = (self.dry.advance(), self.wet.advance());
            f[0] = f[0] * wet + f[2] * dry;
            f[1] = f[1] * wet + f[3] * dry;
            f[2] = 0.0;
            f[3] = 0.0;
        }
        if loudest < 1e-6 {
            self.sleep.note_output(block);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, *};
    use echoline_testkit::{channel, db, max_step, noise, on_channels, peak, rms, sine};

    fn warm(s: ReverbSettings) -> Reverb {
        let mut r = Reverb::new(48000.0);
        r.set(s);
        r.process(&mut [[0.0; 8]; 480]);
        r
    }

    /// Measured time to fall by 60 dB: the slope of the summed energy (Schroeder) from -5 to -35 dB.
    fn measured_time(s: ReverbSettings) -> f32 {
        let mut r = warm(s);
        let seconds = preset_time(s.preset) * s.decay * 1.3 + 0.3;
        // Low-passed click: the preset time is for low and middle tones.
        let mut x = vec![[0.0f32; 8]; (seconds * 48000.0) as usize];
        for i in 0..200 {
            let w = 0.5 - 0.5 * (TAU * i as f32 / 200.0).cos();
            x[i] = [w * 0.1; 8];
        }
        for part in x.chunks_mut(256) {
            r.process(part);
        }
        let mut sum = 0.0f64;
        let mut curve: Vec<f64> = x
            .iter()
            .rev()
            .map(|f| {
                sum += f64::from(f[0]).powi(2) + f64::from(f[1]).powi(2);
                sum
            })
            .collect();
        curve.reverse();
        let at = |d: f64| curve.iter().position(|v| 10.0 * (v / curve[0]).log10() < d).unwrap() as f32;
        (at(-35.0) - at(-5.0)) / 48000.0 * 2.0
    }

    #[test]
    fn the_reverb_time_is_the_promised_one() {
        for (preset, decay) in [(4, 1.0), (13, 0.5), (22, 1.0), (10, 2.0), (28, 1.0)] {
            let s = ReverbSettings {
                preset,
                decay,
                early: 0.0,
                ..Default::default()
            };
            let (want, got) = (preset_time(preset) * decay, measured_time(s));
            assert!(
                (got / want - 1.0).abs() < 0.15,
                "{}: {got:.2} s, expected {want:.2} s",
                preset_name(preset)
            );
        }
    }

    #[test]
    fn no_preset_ever_grows() {
        for preset in 0..PRESETS {
            let mut r = warm(ReverbSettings {
                preset,
                decay: 2.0,
                early: 10.0,
                ..Default::default()
            });
            let mut x = on_channels(&noise(preset as u64, 0.5, 48000), &[0, 1]);
            r.process(&mut x);
            let loud = rms(&channel(&x[24000..], 0));
            assert!(
                db(loud / rms(&noise(1, 0.5, 48000))).abs() < 9.0,
                "{}: {loud}",
                preset_name(preset)
            );
            let mut tail = vec![[0.0f32; 8]; 48000];
            r.process(&mut tail);
            let (early, late) = (rms(&channel(&tail[..12000], 0)), rms(&channel(&tail[36000..], 0)));
            assert!(late < early, "{}", preset_name(preset));
        }
    }

    #[test]
    fn left_and_right_differ_and_pre_delay_is_exact() {
        let mut r = warm(ReverbSettings {
            pre_ms: 200.0,
            ..Default::default()
        });
        let mut x = vec![[0.0f32; 8]; 48000];
        x[0] = [1.0; 8];
        r.process(&mut x);
        assert!(peak(&channel(&x[1..9600], 0)) < 1e-4);
        assert!(peak(&channel(&x[9600..12000], 0)) > 0.01);
        let (l, r) = (channel(&x[24000..], 0), channel(&x[24000..], 1));
        let both: f64 = l.iter().zip(&r).map(|(a, b)| f64::from(a * b)).sum::<f64>() / l.len() as f64;
        assert!((both / (rms(&l) * rms(&r))).abs() < 0.3);
    }

    #[test]
    fn changes_do_not_click_and_silence_sleeps() {
        let mut r = warm(ReverbSettings::default());
        let mut x: Vec<Frame> = on_channels(&sine(150.0, 0.2, 48000.0, 96000), &[0, 1]);
        for (i, part) in x.chunks_mut(480).enumerate() {
            if i >= 40 && i % 20 == 0 {
                let mut s = r.settings();
                match i / 20 % 5 {
                    0 => s.preset = i % PRESETS,
                    1 => s.decay = if s.decay > 1.0 { 0.5 } else { 2.0 },
                    2 => s.early = 10.0 - s.early,
                    3 => s.on = !s.on,
                    _ => s.eq[1].1 = 6.0,
                }
                r.set(s);
            }
            r.process(part);
        }
        // The sine moves 0.004 per frame; the reverb may add some of it.
        assert!(max_step(&channel(&x, 0)) < 0.03, "{}", max_step(&channel(&x, 0)));

        let mut r = warm(ReverbSettings {
            preset: 0,
            ..Default::default()
        });
        r.process(&mut on_channels(&noise(1, 0.5, 4800), &[0, 1]));
        let mut quiet = vec![[0.0f32; 8]; 480];
        for _ in 0..1000 {
            quiet.fill([0.0; 8]);
            r.process(&mut quiet);
        }
        assert!(quiet.iter().all(|f| *f == [0.0; 8]));
        let mut again = on_channels(&noise(1, 0.5, 9600), &[0, 1]);
        r.process(&mut again);
        assert!(peak(&channel(&again, 0)) > 0.05);
    }
}
