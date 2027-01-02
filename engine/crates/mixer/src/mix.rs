//! The audio thread's half: strips, routing and buses.
//!
//! Strip:  input → gate → compressor → EQ → channel tools → limiter → fader and mute → buses
//! Effects: strip sends → reverb, and delay or 5-band compressor → bus returns
//! A1 comes last, because "Listen" (Bus[].Monitor) replaces its sum with the output of another bus.
//! Bus:    sum (or composite patch) + effect returns → mode → EQ, trim, delay → mono/swap → fader and mute → limiter
//!
//! Nothing here allocates, locks or calls the system after [`Mixer::new`].

use crate::meters::{Meters, peaks};
use crate::params::{self, Id, P};
use crate::patch::AsioPatch;
use crate::state::State;
use crate::{BUSES, HARDWARE_STRIPS, INSERT_CHANNELS, STRIPS};
use echoline_dsp::denoise::Denoiser;
use echoline_dsp::dynamics::{CompSettings, Compressor, Gate, GateSettings, Limiter, LimiterKind};
use echoline_dsp::eq::{Band, Eq, FilterType, ToneControl};
use echoline_dsp::gain::{ChannelDelay, Ramp, db_to_gain, fader_to_gain, knob_to_gain};
use echoline_dsp::matrix::{self, BusMode, Matrix, MatrixStage};
use echoline_dsp::multiband::{BandSettings, Multiband};
use echoline_dsp::multitap::{DelaySettings, MultiTap, TapSettings};
use echoline_dsp::pitch::Pitch;
use echoline_dsp::reverb::Reverb;
use echoline_dsp::spatial::Headphones;
use echoline_dsp::voice::{Karaoke, Modulation};
use echoline_dsp::{CHANNELS, Frame};
use rtrb::Consumer;
use std::sync::Arc;

/// Longest piece mixed at once. Settings take effect at the start of a piece.
pub const BLOCK: usize = 64;
type Block = [Frame; BLOCK];
const SILENT: Block = [[0.0; CHANNELS]; BLOCK];
/// One more bus that nobody hears: A1's own mix for the recorder, while "Listen" replaces A1.
const OWN_A1: usize = BUSES;

/// One block of the insert ASIO device's 34 channels: `send` holds the tap signal for the
/// plug-in host, `ret` holds what the host returned. With `active == false` the strips pass
/// through unchanged.
pub struct InsertIo<'a> {
    pub send: &'a mut [[f32; INSERT_CHANNELS]],
    pub ret: &'a [[f32; INSERT_CHANNELS]],
    pub active: bool,
}

struct InsertCtx<'a> {
    send: &'a mut [[f32; INSERT_CHANNELS]],
    ret: &'a [[f32; INSERT_CHANNELS]],
    at: usize,
}

/// The insert channel of one strip channel, or `None` for hardware-strip channels 2..8.
fn insert_slot(strip: usize, channel: usize) -> Option<usize> {
    if strip < HARDWARE_STRIPS {
        (channel < 2).then_some(strip * 2 + channel)
    } else {
        (channel < CHANNELS).then_some(HARDWARE_STRIPS * 2 + (strip - HARDWARE_STRIPS) * CHANNELS + channel)
    }
}

fn apply_insert(on: &[bool; INSERT_CHANNELS], ctx: &mut InsertCtx<'_>, strip: usize, frames: &mut [Frame]) {
    let n = frames.len();
    for channel in 0..CHANNELS {
        let Some(slot) = insert_slot(strip, channel) else {
            continue;
        };
        if !on[slot] {
            continue;
        }
        for t in 0..n {
            ctx.send[ctx.at + t][slot] = frames[t][channel];
            let returned = ctx.ret[ctx.at + t][slot];
            frames[t][channel] = if returned.is_finite() { returned } else { 0.0 };
        }
    }
}

/// What the recorder takes from inside the mixer. The other buses are in the outputs.
pub struct Taps {
    /// The strips after their processing and before the fader.
    pub strips: Vec<Vec<Frame>>,
    /// A1 as it sounds without "Listen".
    pub a1: Vec<Frame>,
}

impl Taps {
    /// `frames`: the longest block that [`Mixer::process_tapped`] gets.
    pub fn new(frames: usize) -> Self {
        Self {
            strips: vec![vec![[0.0; CHANNELS]; frames]; STRIPS],
            a1: vec![[0.0; CHANNELS]; frames],
        }
    }
}

/// Processing that only hardware strips have.
struct Voice {
    noise: Denoiser,
    pitch: Pitch,
    spatial: Headphones,
    enabled: bool,
    height: f32,
    modulation: Modulation,
    gate: Gate,
    comp: Compressor,
    eq: Eq<2>,
}

struct Strip {
    karaoke: Option<Karaoke>,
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
    /// Reverb and delay: the knob, "post fader", and the gains of the two ways.
    fx_knob: [f32; 4],
    fx_post: [bool; 4],
    fx_send: [[Ramp; 2]; 4],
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
    fx_return: [Ramp; 4],
    /// How much of this bus A1 plays instead of its own mix.
    listen: Ramp,
}

/// The internal effects. The delay and the 5-band compressor share one send and return.
struct Effects {
    reverb: Reverb,
    delay: MultiTap,
    multiband: Multiband,
    /// 0 = delay, 1 = compressor.
    use_multiband: Ramp,
    /// Inputs, then outputs, of this piece: reverb, delay or compressor.
    block: [Block; 4],
    spare: Block,
}

struct Player {
    gain: f32,
    on_bus: [bool; BUSES],
    send: [Ramp; BUSES],
    block: Block,
}

pub struct Mixer {
    strips: Vec<Strip>,
    buses: Vec<Bus>,
    player: Player,
    fx: Box<Effects>,
    /// Composite patch: 0 = the bus's own channel, 1.. = an input channel.
    patch: [usize; CHANNELS],
    post_patch: bool,
    insert_on: [bool; INSERT_CHANNELS],
    insert_post: bool,
    asio_patch: AsioPatch,
    out_limiter: bool,
    /// A1 is armed in the recorder, and `OWN_A1` ran in the last piece.
    a1_armed: bool,
    own_a1_runs: bool,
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
                    modulation: Modulation::new(rate),
                    spatial: Headphones::new(rate),
                    pitch: Pitch::new(rate),
                    noise: Denoiser::new(rate),
                    enabled: false,
                    height: 0.0,
                    gate: Gate::new(rate),
                    comp: Compressor::new(rate),
                    eq: Eq::new(rate),
                }),
                tone: ToneControl::new(rate),
                karaoke: (i >= HARDWARE_STRIPS).then(|| Karaoke::new(rate)),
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
                fx_knob: [0.0; 4],
                fx_post: [true; 4],
                fx_send: [[Ramp::new(0.0, rate); 2]; 4],
            })
            .collect();
        let buses = (0..=OWN_A1)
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
                fx_return: [Ramp::new(0.0, rate); 4],
                listen: Ramp::new(0.0, rate),
            })
            .collect();
        let mut m = Self {
            strips,
            buses,
            player: Player {
                gain: 0.0,
                on_bus: [false; BUSES],
                send: [Ramp::new(0.0, rate); BUSES],
                block: SILENT,
            },
            fx: Box::new(Effects {
                reverb: Reverb::new(rate),
                delay: MultiTap::new(rate),
                multiband: Multiband::new(rate),
                use_multiband: Ramp::new(0.0, rate),
                block: [SILENT; 4],
                spare: SILENT,
            }),
            patch: [0; CHANNELS],
            post_patch: false,
            insert_on: [false; INSERT_CHANNELS],
            insert_post: false,
            asio_patch: AsioPatch::new(rate),
            out_limiter: true,
            a1_armed: false,
            own_a1_runs: false,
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
        let voice = self.strips[strip]
            .voice
            .as_ref()
            .map_or(0, |v| v.noise.latency_frames());
        voice + self.strips[strip].limiter.latency_frames() + self.buses[bus].limiter.latency_frames()
    }

    /// Applies queued parameter changes before reading direct ASIO input channels.
    pub fn sync_changes(&mut self) {
        self.take_changes();
    }

    pub fn asio_patch_mut(&mut self) -> &mut AsioPatch {
        &mut self.asio_patch
    }

    /// Mixes one block of any length. `inputs[strip]` and `outputs[bus]` must all be equally long.
    pub fn process(&mut self, inputs: &[&[Frame]; STRIPS], outputs: &mut [&mut [Frame]; BUSES]) {
        self.process_tapped(inputs, outputs, None);
    }

    /// As [`Mixer::process`], and copies the recorder's signals into `taps`.
    pub fn process_tapped(
        &mut self,
        inputs: &[&[Frame]; STRIPS],
        outputs: &mut [&mut [Frame]; BUSES],
        taps: Option<&mut Taps>,
    ) {
        self.process_with_player(inputs, None, outputs, taps);
    }

    /// Mixes strips and an optional `player` stream into `outputs`, copying `taps` for the recorder.
    pub fn process_with_player(
        &mut self,
        inputs: &[&[Frame]; STRIPS],
        player: Option<&[Frame]>,
        outputs: &mut [&mut [Frame]; BUSES],
        taps: Option<&mut Taps>,
    ) {
        self.process_with_player_and_insert(inputs, player, outputs, taps, None);
    }

    /// As [`Mixer::process_with_player`], with the insert ASIO device's 34 channels.
    pub fn process_with_player_and_insert(
        &mut self,
        inputs: &[&[Frame]; STRIPS],
        player: Option<&[Frame]>,
        outputs: &mut [&mut [Frame]; BUSES],
        mut taps: Option<&mut Taps>,
        mut insert: Option<InsertIo<'_>>,
    ) {
        let total = outputs[0].len();
        assert!(
            inputs.iter().all(|x| x.len() == total)
                && player.is_none_or(|p| p.len() == total)
                && outputs.iter().all(|x| x.len() == total)
        );
        if let Some(io) = &insert {
            assert!(io.send.len() >= total && io.ret.len() >= total);
        }
        let mut at = 0;
        while at < total {
            let n = BLOCK.min(total - at);
            self.take_changes();
            for i in 0..STRIPS {
                let ctx = insert.as_mut().filter(|x| x.active).map(|x| InsertCtx {
                    send: &mut *x.send,
                    ret: x.ret,
                    at,
                });
                self.strip(i, &inputs[i][at..at + n], ctx);
            }
            let has_player = if let Some(p) = player {
                let x = &mut self.player.block[..n];
                x.copy_from_slice(&p[at..at + n]);
                for v in x.iter_mut().flatten() {
                    if !v.is_finite() {
                        *v = 0.0;
                    }
                }
                true
            } else {
                false
            };
            self.effects(at, n);
            let [a1, rest @ ..] = &mut *outputs;
            for (b, out) in rest.iter_mut().enumerate() {
                self.sum(b + 1, has_player, &mut out[at..at + n]);
                self.finish(b + 1, &mut out[at..at + n]);
                self.meters.put_bus(b + 1, &peaks(&out[at..at + n]));
            }
            let a1 = &mut a1[at..at + n];
            self.sum(0, has_player, a1);
            self.own_a1(a1, taps.as_deref_mut().map(|t| &mut t.a1[at..at + n]));
            self.listen(a1, rest, at);
            self.finish(0, a1);
            self.meters.put_bus(0, &peaks(a1));
            if let Some(t) = &mut taps {
                for (to, from) in t.strips.iter_mut().zip(&self.pre) {
                    to[at..at + n].copy_from_slice(&from[..n]);
                }
            }
            at += n;
        }
        self.asio_patch.external_frames = 0;
        self.meters.add_frames(total);
    }

    fn strip(&mut self, i: usize, input: &[Frame], mut insert: Option<InsertCtx<'_>>) {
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
        let insert_on = self.insert_on;
        let insert_post = self.insert_post;
        if !insert_post && let Some(ctx) = &mut insert {
            apply_insert(&insert_on, ctx, i, x);
        }
        self.meters.put_strip_in(i, &peaks(x));
        if let Some(v) = &mut s.voice {
            for f in x.iter_mut() {
                f[2..].fill(0.0);
            }
            v.noise.process(x);
            v.gate.process(x);
            v.comp.process(x);
            v.eq.process(x);
            v.modulation.process(x);
            v.pitch.process(x);
            v.spatial.process(x);
            self.meters.put_dynamics(i, v.comp.reduction_db(), v.gate.gain());
        } else {
            s.tone.process(x);
            if let Some(karaoke) = &mut s.karaoke {
                karaoke.process(x);
            }
        }
        s.tools.process(x);
        s.limiter.process(x);
        if insert_post && let Some(ctx) = &mut insert {
            apply_insert(&insert_on, ctx, i, x);
        }
        let y = &mut self.post[i][..n];
        y.copy_from_slice(x);
        s.fader.apply(y);
        self.meters.put_strip_out(i, &peaks(y));
    }

    fn effects(&mut self, at: usize, n: usize) {
        let fx = &mut *self.fx;
        for (k, x) in fx.block.iter_mut().enumerate() {
            x[..n].fill([0.0; CHANNELS]);
            for (i, s) in self.strips[..HARDWARE_STRIPS].iter_mut().enumerate() {
                s.fx_send[k][0].mix_into(&self.pre[i][..n], &mut x[..n]);
                s.fx_send[k][1].mix_into(&self.post[i][..n], &mut x[..n]);
            }
        }
        // The strip tools can fill all channels; the effects are stereo.
        for f in fx.block.iter_mut().flat_map(|x| &mut x[..n]) {
            f[2..].fill(0.0);
        }
        let [reverb, second, ext1, ext2] = &mut fx.block;
        let patch = &mut self.asio_patch;
        if at + n <= patch.external_frames {
            for t in 0..n {
                let send = &mut patch.outgoing[at + t];
                send[..2].copy_from_slice(&ext1[t][..2]);
                send[2..4].copy_from_slice(&ext2[t][..2]);
                let ret = &patch.incoming[at + t];
                ext1[t][..2].copy_from_slice(&ret[..2]);
                ext2[t][..2].copy_from_slice(&ret[2..4]);
            }
        } else {
            ext1[..n].fill([0.0; CHANNELS]);
            ext2[..n].fill([0.0; CHANNELS]);
        }
        fx.reverb.process(&mut reverb[..n]);
        let (x, y) = (&mut second[..n], &mut fx.spare[..n]);
        if fx.use_multiband.is_off() {
            fx.delay.process(x);
        } else if fx.use_multiband.settled() {
            fx.multiband.process(x);
            // The delay's echoes must not wait inside it for the next switch.
            y.fill([0.0; CHANNELS]);
            fx.delay.process(y);
        } else {
            y.copy_from_slice(x);
            fx.delay.process(x);
            fx.multiband.process(y);
            for (a, b) in x.iter_mut().zip(y) {
                let k = fx.use_multiband.advance();
                for c in 0..2 {
                    a[c] += k * (b[c] - a[c]);
                }
            }
        }
    }

    /// Everything that plays on the bus, in the bus mode.
    fn sum(&mut self, b: usize, has_player: bool, out: &mut [Frame]) {
        let n = out.len();
        let bus = &mut self.buses[b];
        out.fill([0.0; CHANNELS]);
        for (s, x) in self.strips.iter_mut().zip(&self.pre) {
            s.send[b].mix_into(&x[..n], out);
        }
        if has_player {
            self.player.send[b].mix_into(&self.player.block[..n], out);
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
        for (ramp, x) in bus.fx_return.iter_mut().zip(&self.fx.block) {
            ramp.mix_into(&x[..n], out);
        }
        bus.mode.process(out);
    }

    /// Finishes A1's own mix for the recorder. It already runs while A1 is only armed, so that its
    /// filters and faders have settled when a recording starts.
    fn own_a1(&mut self, sum: &[Frame], tap: Option<&mut [Frame]>) {
        let run = self.a1_armed || tap.is_some();
        if run && !self.own_a1_runs {
            self.buses[OWN_A1].delay.clear();
        }
        self.own_a1_runs = run;
        if run {
            let mut x = SILENT;
            let x = &mut x[..sum.len()];
            x.copy_from_slice(sum);
            self.finish(OWN_A1, x);
            if let Some(tap) = tap {
                tap.copy_from_slice(x);
            }
        }
    }

    /// Fades A1 to the bus that somebody listens to; `others` are the finished buses from A2 on.
    fn listen(&mut self, a1: &mut [Frame], others: &[&mut [Frame]], at: usize) {
        if self.buses.iter().all(|b| b.listen.is_off()) {
            return;
        }
        for (t, f) in a1.iter_mut().enumerate() {
            let own = *f;
            for (bus, x) in self.buses[1..].iter_mut().zip(others) {
                let k = bus.listen.advance();
                for c in 0..CHANNELS {
                    f[c] += k * (x[at + t][c] - own[c]);
                }
            }
        }
    }

    /// EQ, delay, fader and limiter of the bus.
    fn finish(&mut self, b: usize, out: &mut [Frame]) {
        let bus = &mut self.buses[b];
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
            // A pre-fader send ignores the fader and mute, but not another strip's solo.
            let audible = f32::from(u8::from(!solo || s.solo));
            for k in 0..s.fx_knob.len() {
                let g = knob_to_gain(s.fx_knob[k]);
                s.fx_send[k][0].set(if s.fx_post[k] { 0.0 } else { g * audible });
                s.fx_send[k][1].set(if s.fx_post[k] { g } else { 0.0 });
            }
            for b in 0..BUSES {
                s.send[b].set(if s.on_bus[b] {
                    gain * fader_to_gain(s.layer[b])
                } else {
                    0.0
                });
            }
        }
        let pg = fader_to_gain(self.player.gain);
        for b in 0..BUSES {
            self.player.send[b].set(if self.player.on_bus[b] { pg } else { 0.0 });
        }
        for b in &mut self.buses {
            b.fader.set(if b.mute { 0.0 } else { fader_to_gain(b.gain) });
            b.limiter.set_limit(self.out_limiter.then_some(b.limit_db));
        }
    }

    fn apply(&mut self, id: Id, v: f32) {
        let (p, [i, j, k]) = params::decode(id);
        self.apply_to(p, [i, j, k], v);
        if i == 0 && (p == P::LimTypeOut || p.family().path.starts_with("Bus[]")) {
            self.apply_to(p, [OWN_A1, j, k], v);
        }
    }

    fn apply_to(&mut self, p: P, [i, j, k]: [usize; 3], v: f32) {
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
            P::StripDepth => self.strips[i].pan.1 = v - 0.5,
            P::PitchOn | P::PitchMix | P::PitchShift | P::PitchLow | P::PitchMid | P::PitchHigh => {
                if let Some(voice) = &mut self.strips[i].voice {
                    match p {
                        P::PitchOn => voice.pitch.enable(on),
                        P::PitchMix => voice.pitch.mix(v),
                        P::PitchShift => voice.pitch.shift(v),
                        P::PitchLow => voice.pitch.formant(0, v),
                        P::PitchMid => voice.pitch.formant(1, v),
                        _ => voice.pitch.formant(2, v),
                    }
                }
            }
            P::PitchRecall => {}
            P::StripColorX | P::StripFxX | P::StripFxY => {}
            P::StripColorY => {
                if let Some(voice) = &mut self.strips[i].voice {
                    voice.modulation.set_body(v);
                }
            }
            P::NoiseAmount | P::NoiseThreshold | P::NoiseBypass => {
                if let Some(voice) = &mut self.strips[i].voice {
                    match p {
                        P::NoiseAmount => voice.noise.set_amount(v),
                        P::NoiseThreshold => voice.noise.set_threshold(v),
                        _ => voice.noise.set_bypass(on),
                    }
                }
            }
            P::StripSpatial => {
                if let Some(voice) = &mut self.strips[i].voice {
                    voice.enabled = on;
                }
            }
            P::StripHeight => {
                if let Some(voice) = &mut self.strips[i].voice {
                    voice.height = v;
                }
            }
            P::StripMode => self.strips[i].mode = v as usize,
            P::StripMc => self.strips[i].center_off = on,
            P::StripBass => self.strips[i].tone.set(0, v),
            P::StripMid => self.strips[i].tone.set(1, v),
            P::StripTreble => self.strips[i].tone.set(2, v),
            P::StripKaraoke => {
                if let Some(karaoke) = &mut self.strips[i].karaoke {
                    karaoke.select(v as usize);
                }
            }
            P::StripColor | P::StripChorus | P::StripPhaser | P::StripModRate => {
                if let Some(voice) = &mut self.strips[i].voice {
                    match p {
                        P::StripColor => voice.modulation.set_color(v),
                        P::StripChorus => voice.modulation.set_chorus(v),
                        P::StripPhaser => voice.modulation.set_phaser(v),
                        _ => voice.modulation.set_speed(v),
                    }
                }
            }
            // The simple knobs and A/B act through the detailed settings (State::set).
            P::StripComp | P::StripGate | P::StripEqAb | P::BusEqAb | P::ReverbAb | P::DelayAb => {}
            P::DelayTempo | P::DelayAutoFit | P::C5Link => {}
            P::SendReverb => self.strips[i].fx_knob[0] = v,
            P::SendDelay => self.strips[i].fx_knob[1] = v,
            P::SendFx1 => self.strips[i].fx_knob[2] = v,
            P::SendFx2 => self.strips[i].fx_knob[3] = v,
            P::PostReverb => self.strips[i].fx_post[0] = on,
            P::PostDelay => self.strips[i].fx_post[1] = on,
            P::PostFx1 => self.strips[i].fx_post[2] = on,
            P::PostFx2 => self.strips[i].fx_post[3] = on,
            P::ReturnReverb => self.buses[i].fx_return[0].set(knob_to_gain(v)),
            P::ReturnDelay => self.buses[i].fx_return[1].set(knob_to_gain(v)),
            P::ReturnFx1 => self.buses[i].fx_return[2].set(knob_to_gain(v)),
            P::ReturnFx2 => self.buses[i].fx_return[3].set(knob_to_gain(v)),
            P::InternalFx => self.fx.use_multiband.set(v),
            P::ReverbOn
            | P::ReverbPreset
            | P::ReverbDry
            | P::ReverbWet
            | P::ReverbPre
            | P::ReverbEarly
            | P::ReverbDecay
            | P::ReverbEqF
            | P::ReverbEqGain
            | P::ReverbEqQ => {
                let mut s = self.fx.reverb.settings();
                match p {
                    P::ReverbOn => s.on = on,
                    P::ReverbPreset => s.preset = v as usize,
                    P::ReverbDry => s.dry_db = v,
                    P::ReverbWet => s.wet_db = v,
                    P::ReverbPre => s.pre_ms = v,
                    P::ReverbEarly => s.early = v,
                    P::ReverbDecay => s.decay = v,
                    P::ReverbEqF => s.eq[i].0 = v,
                    P::ReverbEqGain => s.eq[i].1 = v,
                    _ => s.eq[i].2 = v,
                }
                self.fx.reverb.set(s);
            }
            P::DelayOn => self.delay(|s| s.on = on),
            P::DelayDry => self.delay(|s| s.dry_db = v),
            P::DelayWet => self.delay(|s| s.wet_db = v),
            P::DelayPre => self.delay(|s| s.pre_ms = v),
            P::DelayFeedback => self.delay(|s| s.feedback = v),
            P::DelayRatio => self.delay(|s| s.ratio = v),
            P::TapOn => self.tap(i, |t| t.on = on),
            P::TapTime => self.tap(i, |t| t.ms = v),
            P::TapGain => self.tap(i, |t| t.gain_db = v),
            P::TapPan => self.tap(i, |t| t.pan = v),
            P::TapLowPass => self.tap(i, |t| t.low_pass = v),
            P::TapHighPass => self.tap(i, |t| t.high_pass = v),
            P::C5On | P::C5MakeUp | P::C5Gain | P::C5Cross => {
                let mut s = self.fx.multiband.settings();
                match p {
                    P::C5On => s.on = on,
                    P::C5MakeUp => s.make_up = on,
                    P::C5Gain => s.gain_db = v,
                    _ => s.cross[i] = v,
                }
                self.fx.multiband.set(s);
            }
            P::C5BandOn => self.c5(i, |b| b.on = on),
            P::C5GainIn => self.c5(i, |b| b.comp.gain_in_db = v),
            P::C5GainOut => self.c5(i, |b| b.comp.gain_out_db = v),
            P::C5Ratio => self.c5(i, |b| b.comp.ratio = v),
            P::C5Threshold => self.c5(i, |b| b.comp.threshold_db = v),
            P::C5Attack => self.c5(i, |b| b.comp.attack_ms = v),
            P::C5Release => self.c5(i, |b| b.comp.release_ms = v),
            P::C5Knee => self.c5(i, |b| b.comp.knee = v),
            P::C5Limit => self.c5(i, |b| b.limit_db = v),
            P::C5Speed => self.c5(i, |b| b.speed = v),
            P::C5Solo => self.c5(i, |b| b.solo = on),
            P::C5Mute => self.c5(i, |b| b.mute = on),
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
            P::BusMonitor => self.buses[i].listen.set(v),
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
            P::PatchAsio => self.asio_patch.inputs[i].set(v as usize),
            P::PatchFxSend => self.asio_patch.fx_outputs[i].set(v as usize),
            P::PatchFxReturn => self.asio_patch.fx_inputs[i].set(v as usize),
            P::PatchOutA1 => self.asio_patch.outputs[0][i].set(v as usize),
            P::PatchOutA2 => self.asio_patch.outputs[1][i].set(v as usize),
            P::PatchOutA3 => self.asio_patch.outputs[2][i].set(v as usize),
            P::PatchOutA4 => self.asio_patch.outputs[3][i].set(v as usize),
            P::PatchOutA5 => self.asio_patch.outputs[4][i].set(v as usize),
            P::PatchComposite => self.patch[i] = v as usize,
            P::PatchPostFader => self.post_patch = on,
            P::PatchInsert => self.insert_on[i] = on,
            P::PatchPostFxInsert => self.insert_post = on,
            P::OutLimiter => self.out_limiter = on,
            P::RemoteGainLimit => {}
            P::RecArmBus if i == 0 => self.a1_armed = on,
            P::RecGain => self.player.gain = v,
            P::RecBus => self.player.on_bus[i] = on,
            P::RecArmStrip
            | P::RecArmBus
            | P::RecFileType
            | P::RecBits
            | P::RecChannels
            | P::RecMultiTrack
            | P::RecRate
            | P::RecKbps
            | P::RecPreRecord
            | P::RecStopAfter
            | P::RecLoop
            | P::RecPlayOnLoad
            | P::VbanEnable
            | P::VbanInOn
            | P::VbanInPort
            | P::VbanInQuality
            | P::VbanInRoute
            | P::VbanOutOn
            | P::VbanOutPort
            | P::VbanOutQuality
            | P::VbanOutRoute
            | P::VbanOutSr
            | P::VbanOutChannel
            | P::VbanOutBit => {}
        }
        if matches!(
            p,
            P::StripMono
                | P::StripPanX
                | P::StripPanY
                | P::StripMode
                | P::StripMc
                | P::StripDepth
                | P::StripHeight
                | P::StripSpatial
        ) {
            let s = &mut self.strips[i];
            let mut m = strip_mode(s.mode);
            if s.center_off {
                m = matrix::mute_center().then(&m);
            }
            if s.mono {
                m = m.then(&matrix::mono());
            }
            if let Some(voice) = &mut s.voice {
                voice
                    .spatial
                    .set(2.0 * s.pan.0, 2.0 * s.pan.1, 2.0 * voice.height, voice.enabled);
                if voice.enabled {
                    s.tools.set(m);
                    return;
                }
            }
            s.tools.set(m.then(&matrix::pan_surround(
                s.pan.0,
                if s.voice.is_some() { 0.0 } else { s.pan.1 },
            )));
        }
    }

    fn delay(&mut self, change: impl FnOnce(&mut DelaySettings)) {
        let mut s = self.fx.delay.settings();
        change(&mut s);
        self.fx.delay.set(s);
    }

    fn tap(&mut self, k: usize, change: impl FnOnce(&mut TapSettings)) {
        self.delay(|s| change(&mut s.taps[k]));
    }

    fn c5(&mut self, k: usize, change: impl FnOnce(&mut BandSettings)) {
        let mut s = self.fx.multiband.settings();
        change(&mut s.bands[k]);
        self.fx.multiband.set(s);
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
