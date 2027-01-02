//! Compressor, gate and the two limiters.

use crate::eq::MonoBandPass;
use crate::gain::{Ramp, db_to_gain, gain_to_db};
use crate::{CHANNELS, Frame, RAMP_SECONDS};

/// One-pole smoothing factor: after `ms` the value has covered 63 % of the way.
fn pole(ms: f32, rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * rate)).exp()
    }
}

fn loudest(f: &Frame) -> f32 {
    f.iter().fold(0.0, |m, x| m.max(x.abs()))
}

// ---------------------------------------------------------------- compressor

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompSettings {
    pub gain_in_db: f32,
    pub gain_out_db: f32,
    /// 1 = no compression.
    pub ratio: f32,
    pub threshold_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// 0 (hard) .. 1 (soft, 20 dB wide).
    pub knee: f32,
    pub make_up: bool,
}

impl Default for CompSettings {
    fn default() -> Self {
        Self {
            gain_in_db: 0.0,
            gain_out_db: 0.0,
            ratio: 1.0,
            threshold_db: -20.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            knee: 0.5,
            make_up: false,
        }
    }
}

impl CompSettings {
    /// How much a steady level is turned down, in dB (0 or more).
    pub fn reduction_db(&self, level_db: f32) -> f32 {
        let slope = 1.0 - 1.0 / self.ratio;
        let over = level_db - self.threshold_db;
        let knee = self.knee * 20.0;
        if 2.0 * over <= -knee {
            0.0
        } else if 2.0 * over < knee {
            slope * (over + knee / 2.0).powi(2) / (2.0 * knee)
        } else {
            slope * over
        }
    }

    /// Automatic make-up gain: half of what a full-scale signal loses.
    pub fn make_up_db(&self) -> f32 {
        if self.make_up {
            self.reduction_db(0.0) / 2.0
        } else {
            0.0
        }
    }
}

/// Feed-forward compressor; both channels get the same gain, so the stereo image stays.
pub struct Compressor {
    s: CompSettings,
    rate: f32,
    attack: f32,
    release: f32,
    gain_in: Ramp,
    gain_out: Ramp,
    held: f32,
    reduction: f32,
}

impl Compressor {
    pub fn new(rate: f32) -> Self {
        let s = CompSettings::default();
        let (gain_in, gain_out) = (Ramp::new(1.0, rate), Ramp::new(1.0, rate));
        Self {
            s,
            rate,
            attack: pole(s.attack_ms, rate),
            release: pole(s.release_ms, rate),
            gain_in,
            gain_out,
            held: 0.0,
            reduction: 0.0,
        }
    }

    pub fn settings(&self) -> CompSettings {
        self.s
    }

    pub fn set(&mut self, s: CompSettings) {
        self.s = s;
        self.attack = pole(s.attack_ms, self.rate);
        self.release = pole(s.release_ms, self.rate);
        self.gain_in.set(db_to_gain(s.gain_in_db));
        self.gain_out.set(db_to_gain(s.gain_out_db + s.make_up_db()));
    }

    /// The current gain reduction in dB, for the meter.
    pub fn reduction_db(&self) -> f32 {
        self.reduction
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        self.gain_in.apply(block);
        if self.s.ratio > 1.0 || self.reduction > 0.0 {
            for f in block.iter_mut() {
                let want = self.s.reduction_db(gain_to_db(loudest(f)));
                self.held = want.max(self.release * self.held + (1.0 - self.release) * want);
                self.reduction = self.attack * self.reduction + (1.0 - self.attack) * self.held;
                if self.reduction < 1e-4 {
                    self.reduction = 0.0;
                } else {
                    let g = db_to_gain(-self.reduction);
                    for x in f {
                        *x *= g;
                    }
                }
            }
        }
        self.gain_out.apply(block);
    }
}

// ---------------------------------------------------------------- gate

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateSettings {
    /// -60 or lower = gate off.
    pub threshold_db: f32,
    /// How far the closed gate turns the sound down; -60 or lower = silence.
    pub damping_db: f32,
    /// The detector listens only around this frequency; below 100 = listens to everything.
    pub sidechain_hz: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
}

impl Default for GateSettings {
    fn default() -> Self {
        Self {
            threshold_db: -60.0,
            damping_db: -60.0,
            sidechain_hz: 0.0,
            attack_ms: 1.0,
            hold_ms: 100.0,
            release_ms: 200.0,
        }
    }
}

/// The gate closes 3 dB below the level that opens it, so it does not flutter at the threshold.
const GATE_HYSTERESIS_DB: f32 = 3.0;

pub struct Gate {
    s: GateSettings,
    rate: f32,
    filter: MonoBandPass,
    level: f32,
    level_fall: f32,
    open: bool,
    hold: u32,
    gain: f32,
}

impl Gate {
    pub fn new(rate: f32) -> Self {
        Self {
            s: GateSettings::default(),
            rate,
            filter: MonoBandPass::new(rate),
            level: 0.0,
            level_fall: pole(10.0, rate),
            open: true,
            hold: 0,
            gain: 1.0,
        }
    }

    pub fn settings(&self) -> GateSettings {
        self.s
    }

    pub fn set(&mut self, s: GateSettings) {
        self.s = s;
        self.filter
            .set(if s.sidechain_hz >= 100.0 { s.sidechain_hz } else { 0.0 });
    }

    /// 1 = open. For the meter.
    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        let off = self.s.threshold_db <= -60.0;
        if off && self.gain == 1.0 {
            self.open = true;
            return;
        }
        let open_at = db_to_gain(self.s.threshold_db);
        let close_at = db_to_gain(self.s.threshold_db - GATE_HYSTERESIS_DB);
        let floor = if self.s.damping_db <= -60.0 {
            0.0
        } else {
            db_to_gain(self.s.damping_db)
        };
        // The times are for the whole way between closed and open. At least 0.1 ms: no clicks.
        let step = |ms: f32| (1.0 - floor) / (ms.max(0.1) * 0.001 * self.rate);
        let (up, down) = (step(self.s.attack_ms), step(self.s.release_ms));
        let hold = (self.s.hold_ms * 0.001 * self.rate) as u32;
        for f in block {
            let key = if self.s.sidechain_hz >= 100.0 {
                self.filter.process((f[0] + f[1]) * 0.5).abs()
            } else {
                loudest(f)
            };
            self.level = key.max(self.level * self.level_fall);
            if off || self.level >= open_at {
                self.open = true;
                self.hold = hold;
            } else if self.level < close_at {
                if self.hold > 0 {
                    self.hold -= 1;
                } else {
                    self.open = false;
                }
            }
            self.gain = if self.open {
                (self.gain + up).min(1.0)
            } else {
                (self.gain - down).max(floor)
            };
            for x in f {
                *x *= self.gain;
            }
        }
    }
}

// ---------------------------------------------------------------- limiters

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimiterKind {
    /// Acts at once and adds no delay. Can distort a little on hard hits.
    Fast,
    /// Sees peaks 5 ms ahead and turns down before them. Adds 5 ms of delay.
    LookAhead,
}

const LIMITER_RELEASE_MS: f32 = 60.0;

/// Keeps every sample at or below the limit. All channels get the same gain.
pub struct Limiter {
    limit: f32,
    limit_now: Ramp,
    release: f32,
    fast_gain: f32,
    ahead: LookAhead,
    /// 0 = fast, 1 = look-ahead.
    mix: Ramp,
    want: LimiterKind,
    /// Frames until the look-ahead delay line holds real sound after switching to it.
    fill: usize,
}

impl Limiter {
    pub fn new(rate: f32) -> Self {
        Self {
            limit: f32::INFINITY,
            limit_now: Ramp::new(1.0, rate),
            release: pole(LIMITER_RELEASE_MS, rate),
            fast_gain: 1.0,
            ahead: LookAhead::new((rate * RAMP_SECONDS) as usize, pole(LIMITER_RELEASE_MS, rate)),
            mix: Ramp::new(0.0, rate),
            want: LimiterKind::Fast,
            fill: 0,
        }
    }

    /// `None` = no limiting.
    pub fn set_limit(&mut self, limit_db: Option<f32>) {
        let was_off = self.limit.is_infinite();
        self.limit = limit_db.map_or(f32::INFINITY, db_to_gain);
        if self.limit.is_finite() {
            if was_off {
                self.limit_now = self.limit_now.restarted(self.limit);
            }
            self.limit_now.set(self.limit);
        }
    }

    pub fn set_kind(&mut self, kind: LimiterKind) {
        if self.want != kind {
            self.want = kind;
            if kind == LimiterKind::LookAhead && self.mix.is_off() {
                self.ahead.clear();
                self.fill = self.ahead.len;
            }
        }
    }

    /// How fast the gain comes back after a peak. The default is 60 ms.
    pub fn set_release(&mut self, ms: f32, rate: f32) {
        self.release = pole(ms, rate);
        self.ahead.release = self.release;
    }

    pub fn latency_frames(&self) -> usize {
        if self.want == LimiterKind::LookAhead {
            self.ahead.len - 1
        } else {
            0
        }
    }

    /// The current gain, for the meter (1 = not limiting).
    pub fn gain(&self) -> f32 {
        if self.want == LimiterKind::LookAhead {
            self.ahead.gain
        } else {
            self.fast_gain
        }
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        let off = self.limit.is_infinite();
        if off && self.want == LimiterKind::Fast && self.mix.is_off() {
            self.fast_gain = 1.0;
            return;
        }
        // Quiet sound and nothing in motion, the usual case: only look at the peak.
        if self.fast_gain == 1.0 && self.want == LimiterKind::Fast && self.mix.is_off() && self.limit_now.settled() {
            let peak = block
                .iter()
                .fold([0.0f32; CHANNELS], |p, f| std::array::from_fn(|c| p[c].max(f[c].abs())));
            if !off && loudest(&peak) <= self.limit {
                return;
            }
        }
        for f in block {
            let limit = if off { f32::INFINITY } else { self.limit_now.advance() };
            let need = limit / loudest(f).max(1e-9);
            if self.fill > 0 {
                self.fill -= 1;
            } else {
                self.mix
                    .set(if self.want == LimiterKind::LookAhead { 1.0 } else { 0.0 });
            }
            let mix = self.mix.advance();
            // Gain down at once, up slowly.
            let back = 1.0 + (self.fast_gain - 1.0) * self.release;
            self.fast_gain = if back > 0.9999 { need.min(1.0) } else { need.min(back) };
            let ahead = if mix > 0.0 || self.want == LimiterKind::LookAhead {
                self.ahead.tick(f, need.min(1.0))
            } else {
                [0.0; CHANNELS]
            };
            for c in 0..CHANNELS {
                let fast = f[c] * self.fast_gain;
                // The clamp only catches rounding in the last bit.
                f[c] = (fast + mix * (ahead[c] - fast)).clamp(-limit, limit);
            }
        }
    }
}

/// Smallest gain needed in the next 5 ms, then averaged over 5 ms: the gain arrives at a peak's
/// level exactly when the peak leaves the delay line, in a smooth curve.
struct LookAhead {
    len: usize,
    delay: Vec<Frame>,
    /// Sliding minimum: (time, gain) with rising gains; a ring that never grows.
    queue: Vec<(u64, f32)>,
    head: usize,
    count: usize,
    time: u64,
    held: f32,
    release: f32,
    window: Vec<f32>,
    sum: f64,
    gain: f32,
}

impl LookAhead {
    fn new(len: usize, release: f32) -> Self {
        let len = len.max(2);
        Self {
            len,
            delay: vec![[0.0; CHANNELS]; len],
            queue: vec![(0, 1.0); len + 1],
            head: 0,
            count: 0,
            time: 0,
            held: 1.0,
            release,
            window: vec![1.0; len],
            sum: len as f64,
            gain: 1.0,
        }
    }

    fn clear(&mut self) {
        self.delay.fill([0.0; CHANNELS]);
        self.window.fill(1.0);
        self.sum = self.len as f64;
        self.count = 0;
        self.held = 1.0;
        self.gain = 1.0;
    }

    fn tick(&mut self, f: &Frame, need: f32) -> Frame {
        let cap = self.queue.len();
        while self.count > 0 && self.queue[(self.head + self.count - 1) % cap].1 >= need {
            self.count -= 1;
        }
        self.queue[(self.head + self.count) % cap] = (self.time, need);
        self.count += 1;
        if self.queue[self.head].0 + self.len as u64 <= self.time {
            self.head = (self.head + 1) % cap;
            self.count -= 1;
        }
        let lowest = self.queue[self.head].1;
        self.held = lowest.min(1.0 + (self.held - 1.0) * self.release);
        if self.held > 0.99999 {
            self.held = lowest;
        }

        let at = (self.time % self.len as u64) as usize;
        self.sum += f64::from(self.held) - f64::from(self.window[at]);
        self.window[at] = self.held;
        self.gain = (self.sum / self.len as f64) as f32;
        self.delay[at] = *f;
        self.time += 1;
        let old = self.delay[(self.time % self.len as u64) as usize];
        old.map(|x| x * self.gain)
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, *};
    use echoline_testkit::{channel, db, max_step, noise, on_channels, peak, residual, sine, tone};

    const RATE: f64 = 48000.0;

    fn tone_at(db_level: f32, frames: usize) -> Vec<Frame> {
        on_channels(&sine(1000.0, f64::from(db_to_gain(db_level)), RATE, frames), &[0, 1])
    }
    fn level_db(x: &[Frame]) -> f64 {
        db(tone(&channel(x, 0), 1000.0, RATE))
    }

    #[test]
    fn compressor_curve() {
        let s = CompSettings {
            ratio: 4.0,
            threshold_db: -20.0,
            knee: 0.0,
            ..Default::default()
        };
        assert_eq!(s.reduction_db(-30.0), 0.0);
        assert!((s.reduction_db(-8.0) - 9.0).abs() < 1e-5);
        let soft = CompSettings { knee: 1.0, ..s };
        assert_eq!(soft.reduction_db(-30.0), 0.0);
        assert!((soft.reduction_db(-10.0) - 7.5).abs() < 1e-4);
        assert!((soft.reduction_db(-20.0) - 1.875).abs() < 1e-4);
        assert!((CompSettings { make_up: true, ..s }.make_up_db() - 7.5).abs() < 1e-5);
    }

    #[test]
    fn compressor_holds_the_ratio_on_a_steady_tone() {
        let mut c = Compressor::new(48000.0);
        let s = CompSettings {
            ratio: 4.0,
            threshold_db: -20.0,
            knee: 0.0,
            attack_ms: 5.0,
            release_ms: 500.0,
            ..Default::default()
        };
        c.set(s);
        let mut x = tone_at(-8.0, 96000);
        c.process(&mut x);
        let out = level_db(&x[48000..]);
        assert!((out - -17.0).abs() < 0.3, "{out:.2} dB");
        assert!((c.reduction_db() - 9.0).abs() < 0.3);
    }

    #[test]
    fn compressor_attack_time() {
        let mut c = Compressor::new(48000.0);
        c.set(CompSettings {
            ratio: 8.0,
            threshold_db: -20.0,
            knee: 0.0,
            attack_ms: 20.0,
            ..Default::default()
        });
        // A constant level: 63 % of the reduction after one attack time.
        let mut x = vec![[1.0f32; 8]; 960];
        c.process(&mut x);
        assert!((c.reduction_db() - 17.5 * 0.632).abs() < 0.1, "{}", c.reduction_db());
    }

    #[test]
    fn neutral_settings_change_nothing() {
        let x = on_channels(&noise(5, 0.9, 5000), &[0, 1]);
        let mut y = x.clone();
        Compressor::new(48000.0).process(&mut y);
        Gate::new(48000.0).process(&mut y);
        Limiter::new(48000.0).process(&mut y);
        assert!(x == y);
    }

    #[test]
    fn gate_opens_holds_and_closes() {
        let mut g = Gate::new(48000.0);
        g.set(GateSettings {
            threshold_db: -30.0,
            attack_ms: 1.0,
            hold_ms: 50.0,
            release_ms: 100.0,
            ..Default::default()
        });
        let mut quiet = tone_at(-45.0, 48000);
        g.process(&mut quiet);
        assert_eq!(quiet[47999], [0.0; 8]);
        let mut loud = tone_at(-10.0, 4800);
        g.process(&mut loud);
        assert!((level_db(&loud[960..]) + 10.0).abs() < 0.05);
        // -10 falls to -33 dB in 26 ms (detector), then 50 ms hold: still fully open at 70 ms.
        let mut after = tone_at(-45.0, 14400);
        g.process(&mut after[..3360]);
        assert_eq!(g.gain(), 1.0);
        g.process(&mut after[3360..]);
        assert_eq!(g.gain(), 0.0);
    }

    #[test]
    fn gate_damping_and_sidechain() {
        let mut g = Gate::new(48000.0);
        g.set(GateSettings {
            threshold_db: -20.0,
            damping_db: -12.0,
            sidechain_hz: 4000.0,
            hold_ms: 0.0,
            ..Default::default()
        });
        // Loud, but far from the band the detector listens to: stays closed, 12 dB down.
        let mut low = on_channels(&sine(100.0, 0.5, RATE, 48000), &[0, 1]);
        g.process(&mut low);
        assert!((db(tone(&channel(&low[24000..], 0), 100.0, RATE) / 0.5) + 12.0).abs() < 0.1);
        let mut high = on_channels(&sine(4000.0, 0.5, RATE, 9600), &[0, 1]);
        g.process(&mut high);
        assert_eq!(g.gain(), 1.0);
    }

    #[test]
    fn limiters_never_pass_the_limit() {
        for kind in [LimiterKind::Fast, LimiterKind::LookAhead] {
            let mut l = Limiter::new(48000.0);
            l.set_kind(kind);
            l.set_limit(Some(-6.0));
            let limit = db_to_gain(-6.0);
            let mut x = on_channels(&noise(9, 3.0, 96000), &[0, 3]);
            for part in x.chunks_mut(100) {
                l.process(part);
            }
            assert!(x.iter().flatten().all(|v| v.abs() <= limit), "{kind:?}");
            assert!(peak(&channel(&x[48000..], 0)) > limit * 0.5, "{kind:?} is too quiet");
        }
    }

    #[test]
    fn look_ahead_is_clean_and_5_ms_late() {
        let run = |kind| {
            let mut l = Limiter::new(48000.0);
            l.set_kind(kind);
            l.set_limit(Some(0.0));
            let mut x = tone_at(6.0, 96000);
            l.process(&mut x);
            db(residual(&channel(&x[48000..], 0), 1000.0, RATE))
        };
        let (fast, ahead) = (run(LimiterKind::Fast), run(LimiterKind::LookAhead));
        assert!(ahead < -60.0, "look-ahead distortion {ahead:.1} dB");
        assert!(ahead < fast - 10.0, "fast {fast:.1} dB, look-ahead {ahead:.1} dB");

        let mut l = Limiter::new(48000.0);
        l.set_kind(LimiterKind::LookAhead);
        l.process(&mut vec![[0.0; 8]; 4800]);
        assert_eq!(l.latency_frames(), 239);
        let mut x = vec![[0.0; 8]; 480];
        x[0] = [0.5; 8];
        l.process(&mut x);
        assert_eq!(x[239], [0.5; 8]);
    }

    #[test]
    fn switching_the_type_does_not_click() {
        let mut l = Limiter::new(48000.0);
        l.set_limit(Some(0.0));
        let mut x = on_channels(&sine(200.0, 0.5, RATE, 48000), &[0]);
        for (i, part) in x.chunks_mut(64).enumerate() {
            if i % 50 == 25 {
                l.set_kind(if i % 100 == 25 {
                    LimiterKind::LookAhead
                } else {
                    LimiterKind::Fast
                });
            }
            l.process(part);
        }
        // The sine itself moves 0.013 per frame.
        assert!(max_step(&channel(&x, 0)) < 0.025, "{}", max_step(&channel(&x, 0)));
    }
}
