//! The audio thread's half: strips, routing and buses.
//!
//! Strip:  input → gate → compressor → EQ → channel tools → limiter → fader and mute → buses
//! Bus:    sum (or composite patch) → mode → EQ, trim, delay → mono/swap → fader and mute → limiter
//!
//! Nothing here allocates, locks or calls the system after [`Mixer::new`].

use crate::meters::{Meters, peaks};
use crate::params::{self, Id, P};
use crate::state::State;
use crate::{BUSES, HARDWARE_STRIPS, STRIPS};
use echoline_dsp::dynamics::{CompSettings, Compressor, Gate, GateSettings, Limiter, LimiterKind};
use echoline_dsp::eq::{Band, Eq, FilterType, ToneControl};
use echoline_dsp::gain::{ChannelDelay, Ramp, db_to_gain, fader_to_gain};
use echoline_dsp::matrix::{self, BusMode, Matrix, MatrixStage};
use echoline_dsp::{CHANNELS, Frame};
use rtrb::Consumer;
use std::sync::Arc;

/// Longest piece mixed at once. Settings take effect at the start of a piece.
pub const BLOCK: usize = 64;
type Block = [Frame; BLOCK];
const SILENT: Block = [[0.0; CHANNELS]; BLOCK];

/// Processing that only hardware strips have.
struct Voice {
    gate: Gate,
    comp: Compressor,
    eq: Eq<2>,
}

struct Strip {
    voice: Option<Voice>,
    tone: ToneControl,
    tools: MatrixStage,
    limiter: Limiter,
    gain: f32,
    layer: [f32; BUSES],
    on_bus: [bool; BUSES],
    mute: bool,
    solo: bool,
    mono: bool,
    center_off: bool,
    mode: usize,
    pan: (f32, f32),
    /// The gain from this strip to each bus.
    send: [Ramp; BUSES],
    /// Fader and mute without a submix, for the meter and the post-fader patch.
    fader: Ramp,
}

struct Bus {
    mode: MatrixStage,
    composite: Ramp,
    eq: Eq<CHANNELS>,
    trim: [Ramp; CHANNELS],
    delay: ChannelDelay,
    mono: MatrixStage,
    fader: Ramp,
    limiter: Limiter,
    gain: f32,
    mute: bool,
    limit_db: f32,
}

pub struct Mixer {
    strips: Vec<Strip>,
    buses: Vec<Bus>,
    /// Composite patch: 0 = the bus's own channel, 1.. = an input channel.
    patch: [usize; CHANNELS],
    post_patch: bool,
    out_limiter: bool,
    rate: f32,
    queue: Consumer<(Id, f32)>,
    meters: Arc<Meters>,
    /// Strips before (`pre`) and after (`post`) the fader, for this piece.
    pre: Vec<Block>,
    post: Vec<Block>,
}

/// Virtual strip modes: normal, mono, repeat mono, then the bus modes except composite.
fn strip_mode(k: usize) -> Matrix {
    const FROM_BUS: [BusMode; 12] = [
        BusMode::StereoRepeat,
        BusMode::MixDownA,
        BusMode::MixDownB,
        BusMode::UpMixTv,
        BusMode::UpMix21,
        BusMode::UpMix41,
        BusMode::UpMix61,
        BusMode::LeftOnly,
        BusMode::RightOnly,
        BusMode::CenterOnly,
        BusMode::LfeOnly,
        BusMode::RearOnly,
    ];
    match k {
        0 => Matrix::identity(),
        1 => matrix::mono(),
        2 => matrix::repeat_mono(),
        _ => FROM_BUS[k - 3].matrix(),
    }
}

/// Input channel `n` (1..=34) of the composite patch: 5 stereo strips, then 3 x 8 channels.
fn patch_source(n: usize) -> (usize, usize) {
    let n = n - 1;
    let stereo = HARDWARE_STRIPS * 2;
    if n < stereo {
        (n / 2, n % 2)
    } else {
        (HARDWARE_STRIPS + (n - stereo) / CHANNELS, (n - stereo) % CHANNELS)
    }
}

impl Mixer {
    pub(crate) fn new(state: &State, rate: f32, queue: Consumer<(Id, f32)>, meters: Arc<Meters>) -> Self {
        let strips = (0..STRIPS)
            .map(|i| Strip {
                voice: (i < HARDWARE_STRIPS).then(|| Voice {
                    gate: Gate::new(rate),
                    comp: Compressor::new(rate),
                    eq: Eq::new(rate),
                }),
                tone: ToneControl::new(rate),
                tools: MatrixStage::new(rate),
                limiter: Limiter::new(rate),
                gain: 0.0,
                layer: [0.0; BUSES],
                on_bus: [false; BUSES],
                mute: false,
                solo: false,
                mono: false,
                center_off: false,
                mode: 0,
                pan: (0.0, 0.0),
                send: [Ramp::new(0.0, rate); BUSES],
                fader: Ramp::new(0.0, rate),
            })
            .collect();
        let buses = (0..BUSES)
            .map(|_| Bus {
                mode: MatrixStage::new(rate),
                composite: Ramp::new(0.0, rate),
                eq: Eq::new(rate),
                trim: [Ramp::new(1.0, rate); CHANNELS],
                delay: ChannelDelay::new(0.5, rate),
                mono: MatrixStage::new(rate),
                fader: Ramp::new(0.0, rate),
                limiter: Limiter::new(rate),
                gain: 0.0,
                mute: false,
                limit_db: 0.0,
            })
            .collect();
        let mut m = Self {
            strips,
            buses,
            patch: [0; CHANNELS],
            post_patch: false,
            out_limiter: true,
            rate,
            queue,
            meters,
            pre: vec![SILENT; STRIPS],
            post: vec![SILENT; STRIPS],
        };
        for id in 0..params::count() as Id {
            m.apply(id, state.get(id));
        }
        m.route();
        m
    }

    /// The delay of the look-ahead limiters in use, from strip `strip` to bus `bus`.
    pub fn latency_frames(&self, strip: usize, bus: usize) -> usize {
        self.strips[strip].limiter.latency_frames() + self.buses[bus].limiter.latency_frames()
    }

    /// Mixes one block of any length. `inputs[strip]` and `outputs[bus]` must all be equally long.
    pub fn process(&mut self, inputs: &[&[Frame]; STRIPS], outputs: &mut [&mut [Frame]; BUSES]) {
        let total = outputs[0].len();
        assert!(inputs.iter().all(|x| x.len() == total) && outputs.iter().all(|x| x.len() == total));
        let mut at = 0;
        while at < total {
            let n = BLOCK.min(total - at);
            self.take_changes();
            for i in 0..STRIPS {
                self.strip(i, &inputs[i][at..at + n]);
            }
            for b in 0..BUSES {
                self.bus(b, &mut outputs[b][at..at + n]);
            }
            at += n;
        }
        self.meters.add_frames(total);
    }

    fn strip(&mut self, i: usize, input: &[Frame]) {
        let s = &mut self.strips[i];
        let n = input.len();
        let x = &mut self.pre[i][..n];
        x.copy_from_slice(input);
        // A broken app or device can send NaN or infinity. It must not get stuck in a filter.
        for v in x.iter_mut().flatten() {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        self.meters.put_strip_in(i, &peaks(x));
        if let Some(v) = &mut s.voice {
            for f in x.iter_mut() {
                f[2..].fill(0.0);
            }
            v.gate.process(x);
            v.comp.process(x);
            v.eq.process(x);
            self.meters.put_dynamics(i, v.comp.reduction_db(), v.gate.gain());
        } else {
            s.tone.process(x);
        }
        s.tools.process(x);
        s.limiter.process(x);
        let y = &mut self.post[i][..n];
        y.copy_from_slice(x);
        s.fader.apply(y);
        self.meters.put_strip_out(i, &peaks(y));
    }

    fn bus(&mut self, b: usize, out: &mut [Frame]) {
        let n = out.len();
        let bus = &mut self.buses[b];
        out.fill([0.0; CHANNELS]);
        for (s, x) in self.strips.iter_mut().zip(&self.pre) {
            s.send[b].mix_into(&x[..n], out);
        }
        if !bus.composite.is_off() {
            let from = if self.post_patch { &self.post } else { &self.pre };
            for (t, f) in out.iter_mut().enumerate() {
                let k = bus.composite.advance();
                for c in 0..CHANNELS {
                    if self.patch[c] > 0 {
                        let (strip, channel) = patch_source(self.patch[c]);
                        f[c] += k * (from[strip][t][channel] - f[c]);
                    }
                }
            }
        }
        bus.mode.process(out);
        bus.eq.process(out);
        if bus.trim.iter().any(|r| !r.settled() || r.value() != 1.0) {
            for f in out.iter_mut() {
                for c in 0..CHANNELS {
                    f[c] *= bus.trim[c].advance();
                }
            }
        }
        bus.delay.process(out);
        bus.mono.process(out);
        bus.fader.apply(out);
        bus.limiter.process(out);
        self.meters.put_bus(b, &peaks(out));
    }

    fn take_changes(&mut self) {
        let mut any = false;
        while let Ok((id, value)) = self.queue.pop() {
            self.apply(id, value);
            any = true;
        }
        if any {
            self.route();
        }
    }

    /// Sets the targets of all faders and sends from the switches.
    fn route(&mut self) {
        let solo = self.strips.iter().any(|s| s.solo);
        for s in &mut self.strips {
            let heard = !s.mute && (!solo || s.solo);
            let gain = if heard { fader_to_gain(s.gain) } else { 0.0 };
            s.fader.set(gain);
            for b in 0..BUSES {
                s.send[b].set(if s.on_bus[b] {
                    gain * fader_to_gain(s.layer[b])
                } else {
                    0.0
                });
            }
        }
        for b in &mut self.buses {
            b.fader.set(if b.mute { 0.0 } else { fader_to_gain(b.gain) });
            b.limiter.set_limit(self.out_limiter.then_some(b.limit_db));
        }
    }

    fn apply(&mut self, id: Id, v: f32) {
        let (p, [i, j, k]) = params::decode(id);
        let on = v != 0.0;
        let kind = if on { LimiterKind::LookAhead } else { LimiterKind::Fast };
        match p {
            P::StripGain => self.strips[i].gain = v,
            P::StripLayer => self.strips[i].layer[j] = v,
            P::StripBus => self.strips[i].on_bus[j] = on,
            P::StripMute => self.strips[i].mute = on,
            P::StripSolo => self.strips[i].solo = on,
            P::StripLimit => self.strips[i].limiter.set_limit(Some(v)),
            P::LimTypeIn => self.strips[i].limiter.set_kind(kind),
            P::StripMono => self.strips[i].mono = on,
            P::StripPanX => self.strips[i].pan.0 = v,
            P::StripPanY => self.strips[i].pan.1 = v,
            P::StripMode => self.strips[i].mode = v as usize,
            P::StripMc => self.strips[i].center_off = on,
            P::StripBass => self.strips[i].tone.set(0, v),
            P::StripMid => self.strips[i].tone.set(1, v),
            P::StripTreble => self.strips[i].tone.set(2, v),
            // The simple knobs and A/B act through the detailed settings (State::set).
            P::StripComp | P::StripGate | P::StripEqAb | P::BusEqAb => {}
            P::CompGainIn => self.comp(i, |s| s.gain_in_db = v),
            P::CompGainOut => self.comp(i, |s| s.gain_out_db = v),
            P::CompRatio => self.comp(i, |s| s.ratio = v),
            P::CompThreshold => self.comp(i, |s| s.threshold_db = v),
            P::CompAttack => self.comp(i, |s| s.attack_ms = v),
            P::CompRelease => self.comp(i, |s| s.release_ms = v),
            P::CompKnee => self.comp(i, |s| s.knee = v),
            P::CompMakeUp => self.comp(i, |s| s.make_up = on),
            P::GateThreshold => self.gate(i, |s| s.threshold_db = v),
            P::GateDamping => self.gate(i, |s| s.damping_db = v),
            P::GateSidechain => self.gate(i, |s| s.sidechain_hz = v),
            P::GateAttack => self.gate(i, |s| s.attack_ms = v),
            P::GateHold => self.gate(i, |s| s.hold_ms = v),
            P::GateRelease => self.gate(i, |s| s.release_ms = v),
            P::StripEqOn => {
                if let Some(voice) = &mut self.strips[i].voice {
                    voice.eq.set_on(on);
                }
            }
            P::StripCellOn => self.strip_band(i, j, k, |b| b.on = on),
            P::StripCellType => self.strip_band(i, j, k, |b| b.kind = FilterType::ALL[v as usize]),
            P::StripCellF => self.strip_band(i, j, k, |b| b.freq = v),
            P::StripCellGain => self.strip_band(i, j, k, |b| b.gain_db = v),
            P::StripCellQ => self.strip_band(i, j, k, |b| b.q = v),
            P::BusGain => self.buses[i].gain = v,
            P::BusMute => self.buses[i].mute = on,
            P::BusMono => self.buses[i].mono.set(match v as usize {
                1 => matrix::mono(),
                2 => matrix::swap_front(),
                _ => Matrix::identity(),
            }),
            P::BusMode => {
                let mode = BusMode::ALL[v as usize];
                self.buses[i].mode.set(mode.matrix());
                self.buses[i]
                    .composite
                    .set(if mode == BusMode::Composite { 1.0 } else { 0.0 });
            }
            P::BusLimit => self.buses[i].limit_db = v,
            P::LimTypeOut => self.buses[i].limiter.set_kind(kind),
            P::BusEqOn => self.buses[i].eq.set_on(on),
            P::BusTrim => self.buses[i].trim[j].set(db_to_gain(v)),
            P::BusDelay => self.buses[i].delay.set(j, (v * 0.001 * self.rate).round() as usize),
            P::BusCellOn => self.bus_band(i, j, k, |b| b.on = on),
            P::BusCellType => self.bus_band(i, j, k, |b| b.kind = FilterType::ALL[v as usize]),
            P::BusCellF => self.bus_band(i, j, k, |b| b.freq = v),
            P::BusCellGain => self.bus_band(i, j, k, |b| b.gain_db = v),
            P::BusCellQ => self.bus_band(i, j, k, |b| b.q = v),
            P::PatchComposite => self.patch[i] = v as usize,
            P::PatchPostFader => self.post_patch = on,
            P::OutLimiter => self.out_limiter = on,
        }
        if matches!(
            p,
            P::StripMono | P::StripPanX | P::StripPanY | P::StripMode | P::StripMc
        ) {
            let s = &mut self.strips[i];
            let mut m = strip_mode(s.mode);
            if s.center_off {
                m = matrix::mute_center().then(&m);
            }
            if s.mono {
                m = m.then(&matrix::mono());
            }
            s.tools.set(m.then(&matrix::pan_surround(s.pan.0, s.pan.1)));
        }
    }

    fn comp(&mut self, i: usize, change: impl FnOnce(&mut CompSettings)) {
        if let Some(v) = &mut self.strips[i].voice {
            let mut s = v.comp.settings();
            change(&mut s);
            v.comp.set(s);
        }
    }

    fn gate(&mut self, i: usize, change: impl FnOnce(&mut GateSettings)) {
        if let Some(v) = &mut self.strips[i].voice {
            let mut s = v.gate.settings();
            change(&mut s);
            v.gate.set(s);
        }
    }

    fn strip_band(&mut self, i: usize, channel: usize, band: usize, change: impl FnOnce(&mut Band)) {
        if let Some(v) = &mut self.strips[i].voice {
            let mut b = v.eq.band(channel, band);
            change(&mut b);
            v.eq.set_band(channel, band, b);
        }
    }

    fn bus_band(&mut self, i: usize, channel: usize, band: usize, change: impl FnOnce(&mut Band)) {
        let eq = &mut self.buses[i].eq;
        let mut b = eq.band(channel, band);
        change(&mut b);
        eq.set_band(channel, band, b);
    }
}
