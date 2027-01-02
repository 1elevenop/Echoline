//! The one parameter table. Every control has one name, range and default here, and the app,
//! scripts, MIDI and saved files all use it. docs/ROADMAP-MIXER.md lists the full set; a
//! parameter appears here only when the feature behind it exists.

use std::collections::HashMap;
use std::sync::LazyLock;

/// A parameter's place in the table. Saved files use names, so ids may change between versions.
pub type Id = u16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Int,
    Float,
}

#[derive(Debug)]
pub struct Family {
    /// `[]` is an index; `{bus}` is A1..A5, B1..B3.
    pub path: &'static str,
    /// The first index: virtual-strip parameters start at 5, and `Bus[].Monitor` at 1.
    pub first: usize,
    pub dims: &'static [usize],
    pub kind: Kind,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
}

impl Family {
    const fn count(&self) -> usize {
        let mut n = 1;
        let mut i = 0;
        while i < self.dims.len() {
            n *= self.dims[i];
            i += 1;
        }
        n
    }
}

macro_rules! families {
    ($($(#[$doc:meta])* $id:ident: $path:literal, $first:literal, $dims:expr, $kind:ident, $min:literal, $max:literal, $def:literal, $unit:literal;)*) => {
        /// The parameter families, in table order.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(usize)]
        pub enum P { $($(#[$doc])* $id),* }
        impl P {
            pub const ALL: &[P] = &[$(P::$id),*];
        }
        pub static FAMILIES: &[Family] = &[$(Family {
            path: $path, first: $first, dims: $dims, kind: Kind::$kind,
            min: $min, max: $max, default: $def, unit: $unit,
        }),*];
    };
}

families! {
    StripGain: "Strip[].Gain", 0, &[8], Float, -60.0, 12.0, 0.0, "dB";
    StripLayer: "Strip[].GainLayer[]", 0, &[8, 8], Float, -60.0, 12.0, 0.0, "dB";
    StripBus: "Strip[].{bus}", 0, &[8, 8], Bool, 0.0, 1.0, 0.0, "";
    StripMute: "Strip[].Mute", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    StripSolo: "Strip[].Solo", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    StripMono: "Strip[].Mono", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    StripLimit: "Strip[].Limit", 0, &[8], Float, -40.0, 12.0, 12.0, "dB";
    StripPanX: "Strip[].Pan_x", 0, &[8], Float, -0.5, 0.5, 0.0, "";
    // Virtual strips only.
    StripPanY: "Strip[].Pan_y", 5, &[3], Float, -0.5, 0.5, 0.0, "";
    StripMode: "Strip[].Mode", 5, &[3], Int, 0.0, 14.0, 0.0, "";
    StripMc: "Strip[].MC", 5, &[3], Bool, 0.0, 1.0, 0.0, "";
    StripBass: "Strip[].EQGain1", 5, &[3], Float, -12.0, 12.0, 0.0, "dB";
    StripMid: "Strip[].EQGain2", 5, &[3], Float, -12.0, 12.0, 0.0, "dB";
    StripTreble: "Strip[].EQGain3", 5, &[3], Float, -12.0, 12.0, 0.0, "dB";
    // Hardware strips only.
    StripComp: "Strip[].Comp", 0, &[5], Float, 0.0, 10.0, 0.0, "";
    CompGainIn: "Strip[].Comp.GainIn", 0, &[5], Float, -24.0, 24.0, 0.0, "dB";
    CompGainOut: "Strip[].Comp.GainOut", 0, &[5], Float, -24.0, 24.0, 0.0, "dB";
    CompRatio: "Strip[].Comp.Ratio", 0, &[5], Float, 1.0, 8.0, 1.0, "";
    CompThreshold: "Strip[].Comp.Threshold", 0, &[5], Float, -40.0, -3.0, -20.0, "dB";
    CompAttack: "Strip[].Comp.Attack", 0, &[5], Float, 0.0, 200.0, 10.0, "ms";
    CompRelease: "Strip[].Comp.Release", 0, &[5], Float, 0.0, 5000.0, 100.0, "ms";
    CompKnee: "Strip[].Comp.Knee", 0, &[5], Float, 0.0, 1.0, 0.5, "";
    CompMakeUp: "Strip[].Comp.MakeUp", 0, &[5], Bool, 0.0, 1.0, 1.0, "";
    StripGate: "Strip[].Gate", 0, &[5], Float, 0.0, 10.0, 0.0, "";
    StripColor: "Strip[].Color", 0, &[5], Float, -6.0, 6.0, 0.0, "dB";
    StripColorX: "Strip[].Color_x", 0, &[5], Float, -0.5, 0.5, 0.0, "";
    StripColorY: "Strip[].Color_y", 0, &[5], Float, 0.0, 1.0, 0.5, "";
    StripFxX: "Strip[].fx_x", 0, &[5], Float, -0.5, 0.5, 0.0, "";
    StripFxY: "Strip[].fx_y", 0, &[5], Float, 0.0, 1.0, 0.0, "";
    StripChorus: "Strip[].Chorus", 0, &[5], Float, 0.0, 1.0, 0.0, "";
    StripPhaser: "Strip[].Phaser", 0, &[5], Float, 0.0, 1.0, 0.0, "";
    StripModRate: "Strip[].ModRate", 0, &[5], Float, 0.05, 8.0, 0.5, "Hz";
    StripKaraoke: "Strip[].Karaoke", 5, &[3], Int, 0.0, 4.0, 0.0, "";
    StripSpatial: "Strip[].Binaural", 0, &[5], Bool, 0.0, 1.0, 0.0, "";
    PitchOn: "Strip[].Pitch.On", 0, &[5], Bool, 0.0, 1.0, 0.0, "";
    NoiseAmount: "Strip[].Denoiser", 0, &[5], Float, 0.0, 10.0, 0.0, "";
    NoiseThreshold: "Strip[].Denoiser.Threshold", 0, &[5], Float, 0.0, 10.0, 5.0, "";
    NoiseBypass: "Strip[].Denoiser.Bypass", 0, &[5], Bool, 0.0, 1.0, 0.0, "";
    PitchMix: "Strip[].Pitch.DryWet", 0, &[5], Float, -100.0, 100.0, 100.0, "%";
    PitchShift: "Strip[].Pitch.PitchValue", 0, &[5], Float, -12.0, 12.0, 0.0, "st";
    PitchLow: "Strip[].Pitch.LoFormant", 0, &[5], Float, -12.0, 12.0, 0.0, "st";
    PitchMid: "Strip[].Pitch.MedFormant", 0, &[5], Float, -12.0, 12.0, 0.0, "st";
    PitchHigh: "Strip[].Pitch.HiFormant", 0, &[5], Float, -12.0, 12.0, 0.0, "st";
    PitchRecall: "Strip[].Pitch.RecallPreset", 0, &[5], Int, 0.0, 7.0, 0.0, "";
    StripDepth: "Strip[].Pan_y", 0, &[5], Float, 0.0, 1.0, 0.5, "";
    StripHeight: "Strip[].Pan_z", 0, &[5], Float, -0.5, 0.5, 0.0, "";
    GateThreshold: "Strip[].Gate.Threshold", 0, &[5], Float, -60.0, -10.0, -60.0, "dB";
    GateDamping: "Strip[].Gate.Damping", 0, &[5], Float, -60.0, -10.0, -60.0, "dB";
    GateSidechain: "Strip[].Gate.BPSidechain", 0, &[5], Float, 0.0, 4000.0, 0.0, "Hz";
    GateAttack: "Strip[].Gate.Attack", 0, &[5], Float, 0.0, 1000.0, 1.0, "ms";
    GateHold: "Strip[].Gate.Hold", 0, &[5], Float, 0.0, 5000.0, 100.0, "ms";
    GateRelease: "Strip[].Gate.Release", 0, &[5], Float, 0.0, 5000.0, 200.0, "ms";
    StripEqOn: "Strip[].EQ.on", 0, &[5], Bool, 0.0, 1.0, 0.0, "";
    StripEqAb: "Strip[].EQ.AB", 0, &[5], Int, 0.0, 1.0, 0.0, "";
    StripCellOn: "Strip[].EQ.channel[].cell[].on", 0, &[5, 2, 6], Bool, 0.0, 1.0, 0.0, "";
    StripCellType: "Strip[].EQ.channel[].cell[].type", 0, &[5, 2, 6], Int, 0.0, 6.0, 0.0, "";
    StripCellF: "Strip[].EQ.channel[].cell[].f", 0, &[5, 2, 6], Float, 20.0, 20000.0, 1000.0, "Hz";
    StripCellGain: "Strip[].EQ.channel[].cell[].gain", 0, &[5, 2, 6], Float, -36.0, 18.0, 0.0, "dB";
    StripCellQ: "Strip[].EQ.channel[].cell[].q", 0, &[5, 2, 6], Float, 0.1, 100.0, 1.0, "";
    SendReverb: "Strip[].Reverb", 0, &[5], Float, 0.0, 10.0, 0.0, "";
    SendDelay: "Strip[].Delay", 0, &[5], Float, 0.0, 10.0, 0.0, "";
    SendFx1: "Strip[].Fx1", 0, &[5], Float, 0.0, 10.0, 0.0, "";
    SendFx2: "Strip[].Fx2", 0, &[5], Float, 0.0, 10.0, 0.0, "";
    PostReverb: "Strip[].PostReverb", 0, &[5], Bool, 0.0, 1.0, 1.0, "";
    PostDelay: "Strip[].PostDelay", 0, &[5], Bool, 0.0, 1.0, 1.0, "";
    PostFx1: "Strip[].PostFx1", 0, &[5], Bool, 0.0, 1.0, 1.0, "";
    PostFx2: "Strip[].PostFx2", 0, &[5], Bool, 0.0, 1.0, 1.0, "";
    BusGain: "Bus[].Gain", 0, &[8], Float, -60.0, 12.0, 0.0, "dB";
    BusMute: "Bus[].Mute", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    BusMono: "Bus[].Mono", 0, &[8], Int, 0.0, 2.0, 0.0, "";
    BusMode: "Bus[].mode", 0, &[8], Int, 0.0, 13.0, 0.0, "";
    /// "Listen": A1 plays this bus alone. One bus at a time; never saved.
    BusMonitor: "Bus[].Monitor", 1, &[7], Bool, 0.0, 1.0, 0.0, "";
    BusLimit: "Bus[].Limit", 0, &[8], Float, -20.0, 0.0, 0.0, "dB";
    BusEqOn: "Bus[].EQ.on", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    BusEqAb: "Bus[].EQ.AB", 0, &[8], Int, 0.0, 1.0, 0.0, "";
    BusTrim: "Bus[].EQ.channel[].Trim", 0, &[8, 8], Float, -24.0, 24.0, 0.0, "dB";
    BusDelay: "Bus[].EQ.channel[].Delay", 0, &[8, 8], Float, 0.0, 500.0, 0.0, "ms";
    BusCellOn: "Bus[].EQ.channel[].cell[].on", 0, &[8, 8, 6], Bool, 0.0, 1.0, 0.0, "";
    BusCellType: "Bus[].EQ.channel[].cell[].type", 0, &[8, 8, 6], Int, 0.0, 6.0, 0.0, "";
    BusCellF: "Bus[].EQ.channel[].cell[].f", 0, &[8, 8, 6], Float, 20.0, 20000.0, 1000.0, "Hz";
    BusCellGain: "Bus[].EQ.channel[].cell[].gain", 0, &[8, 8, 6], Float, -36.0, 18.0, 0.0, "dB";
    BusCellQ: "Bus[].EQ.channel[].cell[].q", 0, &[8, 8, 6], Float, 0.1, 100.0, 1.0, "";
    ReturnReverb: "Bus[].ReturnReverb", 0, &[8], Float, 0.0, 10.0, 0.0, "";
    ReturnDelay: "Bus[].ReturnDelay", 0, &[8], Float, 0.0, 10.0, 0.0, "";
    ReturnFx1: "Bus[].ReturnFx1", 0, &[8], Float, 0.0, 10.0, 0.0, "";
    ReturnFx2: "Bus[].ReturnFx2", 0, &[8], Float, 0.0, 10.0, 0.0, "";
    ReverbOn: "Fx.Reverb.On", 0, &[], Bool, 0.0, 1.0, 1.0, "";
    ReverbAb: "Fx.Reverb.AB", 0, &[], Int, 0.0, 1.0, 0.0, "";
    // echoline_dsp::reverb::preset_name gives the names.
    ReverbPreset: "Fx.Reverb.Preset", 0, &[], Int, 0.0, 29.0, 22.0, "";
    ReverbDry: "Fx.Reverb.Dry", 0, &[], Float, -60.0, 0.0, -60.0, "dB";
    ReverbWet: "Fx.Reverb.Wet", 0, &[], Float, -60.0, 0.0, 0.0, "dB";
    ReverbPre: "Fx.Reverb.PreDelay", 0, &[], Float, 0.0, 1000.0, 0.0, "ms";
    ReverbEarly: "Fx.Reverb.EarlyRef", 0, &[], Float, 0.0, 10.0, 5.0, "";
    ReverbDecay: "Fx.Reverb.Decay", 0, &[], Float, 0.5, 2.0, 1.0, "x";
    ReverbEqF: "Fx.Reverb.EQ[].f", 0, &[3], Float, 20.0, 20000.0, 1000.0, "Hz";
    ReverbEqGain: "Fx.Reverb.EQ[].gain", 0, &[3], Float, -36.0, 18.0, 0.0, "dB";
    ReverbEqQ: "Fx.Reverb.EQ[].q", 0, &[3], Float, 0.1, 100.0, 1.0, "";
    DelayOn: "Fx.Delay.On", 0, &[], Bool, 0.0, 1.0, 1.0, "";
    DelayAb: "Fx.Delay.AB", 0, &[], Int, 0.0, 1.0, 0.0, "";
    DelayDry: "Fx.Delay.Dry", 0, &[], Float, -60.0, 0.0, -60.0, "dB";
    DelayWet: "Fx.Delay.Wet", 0, &[], Float, -60.0, 0.0, 0.0, "dB";
    DelayPre: "Fx.Delay.PreDelay", 0, &[], Float, 0.0, 1000.0, 0.0, "ms";
    DelayFeedback: "Fx.Delay.Feedback", 0, &[], Float, 0.0, 95.0, 0.0, "%";
    DelayTempo: "Fx.Delay.Tempo", 0, &[], Float, 30.0, 300.0, 120.0, "BPM";
    DelayRatio: "Fx.Delay.TimeRatio", 0, &[], Float, 0.5, 2.0, 1.0, "x";
    DelayAutoFit: "Fx.Delay.AutoFit", 0, &[], Bool, 0.0, 1.0, 1.0, "";
    TapOn: "Fx.Delay.Tap[].On", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    TapTime: "Fx.Delay.Tap[].Time", 0, &[8], Float, 0.0, 2000.0, 250.0, "ms";
    TapGain: "Fx.Delay.Tap[].Gain", 0, &[8], Float, -60.0, 0.0, 0.0, "dB";
    TapPan: "Fx.Delay.Tap[].Pan", 0, &[8], Float, -1.0, 1.0, 0.0, "";
    TapLowPass: "Fx.Delay.Tap[].LPF", 0, &[8], Float, 20.0, 20000.0, 20000.0, "Hz";
    TapHighPass: "Fx.Delay.Tap[].HPF", 0, &[8], Float, 20.0, 20000.0, 20.0, "Hz";
    C5On: "Fx.C5.On", 0, &[], Bool, 0.0, 1.0, 1.0, "";
    // 0 = bands move alone, 1 = to the same value, 2 = by the same amount.
    C5Link: "Fx.C5.Link", 0, &[], Int, 0.0, 2.0, 0.0, "";
    C5MakeUp: "Fx.C5.MakeUp", 0, &[], Bool, 0.0, 1.0, 0.0, "";
    C5Gain: "Fx.C5.Gain", 0, &[], Float, -24.0, 24.0, 0.0, "dB";
    C5Cross: "Fx.C5.Cross[]", 0, &[4], Float, 20.0, 20000.0, 1000.0, "Hz";
    C5BandOn: "Fx.C5.Band[].On", 0, &[5], Bool, 0.0, 1.0, 1.0, "";
    C5GainIn: "Fx.C5.Band[].GainIn", 0, &[5], Float, -24.0, 24.0, 0.0, "dB";
    C5GainOut: "Fx.C5.Band[].GainOut", 0, &[5], Float, -24.0, 24.0, 0.0, "dB";
    C5Ratio: "Fx.C5.Band[].Ratio", 0, &[5], Float, 1.0, 8.0, 2.0, "";
    C5Threshold: "Fx.C5.Band[].Threshold", 0, &[5], Float, -40.0, -3.0, -24.0, "dB";
    C5Attack: "Fx.C5.Band[].Attack", 0, &[5], Float, 0.0, 200.0, 10.0, "ms";
    C5Release: "Fx.C5.Band[].Release", 0, &[5], Float, 0.0, 5000.0, 100.0, "ms";
    C5Knee: "Fx.C5.Band[].Knee", 0, &[5], Float, 0.0, 1.0, 0.5, "";
    C5Limit: "Fx.C5.Band[].Limit", 0, &[5], Float, -40.0, 0.0, 0.0, "dB";
    C5Speed: "Fx.C5.Band[].Speed", 0, &[5], Float, 0.0, 10.0, 5.0, "";
    C5Solo: "Fx.C5.Band[].Solo", 0, &[5], Bool, 0.0, 1.0, 0.0, "";
    C5Mute: "Fx.C5.Band[].Mute", 0, &[5], Bool, 0.0, 1.0, 0.0, "";
    InternalFx: "Option.InternalFx", 0, &[], Int, 0.0, 1.0, 0.0, "";
    PatchAsio: "Patch.asio[]", 0, &[10], Int, 0.0, 64.0, 0.0, "";
    PatchFxSend: "Patch.FxSend[]", 0, &[4], Int, 0.0, 64.0, 0.0, "";
    PatchFxReturn: "Patch.FxReturn[]", 0, &[4], Int, 0.0, 64.0, 0.0, "";
    PatchOutA1: "Patch.OutA1[]", 0, &[8], Int, 0.0, 64.0, 0.0, "";
    PatchOutA2: "Patch.OutA2[]", 0, &[8], Int, 0.0, 64.0, 0.0, "";
    PatchOutA3: "Patch.OutA3[]", 0, &[8], Int, 0.0, 64.0, 0.0, "";
    PatchOutA4: "Patch.OutA4[]", 0, &[8], Int, 0.0, 64.0, 0.0, "";
    PatchOutA5: "Patch.OutA5[]", 0, &[8], Int, 0.0, 64.0, 0.0, "";
    PatchComposite: "Patch.composite[]", 0, &[8], Int, 0.0, 34.0, 0.0, "";
    PatchPostFader: "Patch.PostFaderComposite", 0, &[], Bool, 0.0, 1.0, 0.0, "";
    PatchInsert: "Patch.insert[]", 0, &[34], Bool, 0.0, 1.0, 0.0, "";
    PatchPostFxInsert: "Patch.PostFxInsert", 0, &[], Bool, 0.0, 1.0, 0.0, "";
    LimTypeIn: "Option.LimTypeIn[]", 0, &[8], Int, 0.0, 1.0, 0.0, "";
    LimTypeOut: "Option.LimTypeOut[]", 0, &[8], Int, 0.0, 1.0, 0.0, "";
    OutLimiter: "Option.OutLimiter", 0, &[], Bool, 0.0, 1.0, 1.0, "";
    RemoteGainLimit: "Option.RemoteGainLimit", 0, &[], Bool, 0.0, 1.0, 0.0, "";
    // The recorder reads these at its next start.
    RecArmStrip: "Recorder.ArmStrip[]", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    RecArmBus: "Recorder.ArmBus[]", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    // 0 = WAV, 1 = BWF, 2 = AIFF, 3 = MP3.
    RecFileType: "Recorder.FileType", 0, &[], Int, 0.0, 3.0, 0.0, "";
    // 16, 24 or 32 (floating point).
    RecBits: "Recorder.bitResolution", 0, &[], Int, 16.0, 32.0, 24.0, "bit";
    RecChannels: "Recorder.Channel", 0, &[], Int, 1.0, 8.0, 2.0, "";
    /// On: one file per armed strip and bus. Off: all of them mixed into one file.
    RecMultiTrack: "Recorder.mode.MultiTrack", 0, &[], Bool, 0.0, 1.0, 1.0, "";
    /// File sample rate in Hz; 0 = follow the mix rate.
    RecRate: "Recorder.samplerate", 0, &[], Int, 0.0, 192000.0, 0.0, "Hz";
    /// MP3 bitrate in kbps.
    RecKbps: "Recorder.kbps", 0, &[], Int, 32.0, 320.0, 192.0, "kbps";
    /// Seconds kept in memory before recording starts.
    RecPreRecord: "Recorder.PreRecord", 0, &[], Int, 0.0, 30.0, 0.0, "s";
    /// Stop automatically after this many seconds; 0 = off.
    RecStopAfter: "Recorder.StopAfter", 0, &[], Int, 0.0, 86400.0, 0.0, "s";
    RecGain: "Recorder.gain", 0, &[], Float, -60.0, 12.0, 0.0, "dB";
    RecBus: "Recorder.{bus}", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    RecLoop: "Recorder.mode.Loop", 0, &[], Bool, 0.0, 1.0, 0.0, "";
    RecPlayOnLoad: "Recorder.mode.PlayOnLoad", 0, &[], Bool, 0.0, 1.0, 0.0, "";
    VbanEnable: "vban.Enable", 0, &[], Bool, 0.0, 1.0, 0.0, "";
    VbanInOn: "vban.instream[].on", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    VbanInPort: "vban.instream[].port", 0, &[8], Int, 1.0, 65535.0, 6980.0, "";
    VbanInQuality: "vban.instream[].quality", 0, &[8], Int, 0.0, 4.0, 1.0, "";
    VbanInRoute: "vban.instream[].route", 0, &[8], Int, 0.0, 7.0, 0.0, "";
    VbanOutOn: "vban.outstream[].on", 0, &[8], Bool, 0.0, 1.0, 0.0, "";
    VbanOutPort: "vban.outstream[].port", 0, &[8], Int, 1.0, 65535.0, 6980.0, "";
    VbanOutQuality: "vban.outstream[].quality", 0, &[8], Int, 0.0, 4.0, 1.0, "";
    VbanOutRoute: "vban.outstream[].route", 0, &[8], Int, 0.0, 7.0, 0.0, "";
    VbanOutSr: "vban.outstream[].sr", 0, &[8], Int, 11025.0, 96000.0, 48000.0, "Hz";
    VbanOutChannel: "vban.outstream[].channel", 0, &[8], Int, 1.0, 8.0, 2.0, "";
    VbanOutBit: "vban.outstream[].bit", 0, &[8], Int, 16.0, 24.0, 16.0, "bit";
}

pub const BUS_NAMES: [&str; 8] = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];

/// Names for `Bus[i].mode.<name> = 1`, in the order of `echoline_dsp::matrix::BusMode::ALL`.
pub const MODE_NAMES: [&str; 14] = [
    "normal",
    "Amix",
    "Bmix",
    "Repeat",
    "Composite",
    "TVMix",
    "UpMix21",
    "UpMix41",
    "UpMix61",
    "LeftOnly",
    "RightOnly",
    "CenterOnly",
    "LFEOnly",
    "RearOnly",
];

static BASES: LazyLock<Vec<usize>> = LazyLock::new(|| {
    let mut at = 0;
    let mut v = Vec::new();
    for f in FAMILIES {
        v.push(at);
        at += f.count();
    }
    v.push(at);
    v
});

/// Number of parameters in the table.
pub fn count() -> usize {
    BASES[FAMILIES.len()]
}

impl P {
    pub fn family(self) -> &'static Family {
        &FAMILIES[self as usize]
    }

    /// The id of one parameter. The indexes are the ones in the name (`Strip[5].MC` is `&[5]`).
    pub fn id(self, index: &[usize]) -> Id {
        let f = self.family();
        assert_eq!(index.len(), f.dims.len(), "{}", f.path);
        let mut n = 0;
        for (d, &i) in index.iter().enumerate() {
            let i = if d == 0 {
                i.checked_sub(f.first).expect("index below the first one")
            } else {
                i
            };
            assert!(i < f.dims[d], "{}: index {i}", f.path);
            n = n * f.dims[d] + i;
        }
        (BASES[self as usize] + n) as Id
    }
}

/// The family and indexes of an id.
pub fn decode(id: Id) -> (P, [usize; 3]) {
    let id = usize::from(id);
    let k = BASES.partition_point(|&b| b <= id) - 1;
    let f = &FAMILIES[k];
    let mut n = id - BASES[k];
    let mut index = [0; 3];
    for d in (0..f.dims.len()).rev() {
        index[d] = n % f.dims[d];
        n /= f.dims[d];
    }
    index[0] += f.first;
    (P::ALL[k], index)
}

pub fn name(id: Id) -> String {
    let (p, index) = decode(id);
    let mut out = String::new();
    let mut rest = p.family().path;
    for i in &index[..p.family().dims.len()] {
        let square = rest.find("[]").unwrap_or(usize::MAX);
        let bus = rest.find("{bus}").unwrap_or(usize::MAX);
        if square < bus {
            out += &format!("{}[{i}]", &rest[..square]);
            rest = &rest[square + 2..];
        } else {
            out += &rest[..bus];
            out += BUS_NAMES[*i];
            rest = &rest[bus + 5..];
        }
    }
    out + rest
}

static NAMES: LazyLock<HashMap<String, Id>> = LazyLock::new(|| {
    (0..count() as Id)
        .map(|id| (name(id).to_ascii_lowercase(), id))
        .collect()
});

/// Finds a parameter by name; upper and lower case are the same.
pub fn find(name: &str) -> Option<Id> {
    NAMES.get(&name.trim().to_ascii_lowercase()).copied()
}

/// `Bus[2].mode.Amix` → the mode parameter of bus 2 and the value of that mode.
pub fn find_mode(name: &str) -> Option<(Id, f32)> {
    let lower = name.trim().to_ascii_lowercase();
    let (id, mode) = lower.rsplit_once('.')?;
    let id = find(id).filter(|&id| decode(id).0 == P::BusMode)?;
    let k = MODE_NAMES.iter().position(|m| m.eq_ignore_ascii_case(mode))?;
    Some((id, k as f32))
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParamError {
    Unknown(String),
    Range {
        name: String,
        value: f32,
        min: f32,
        max: f32,
    },
    NotWhole {
        name: String,
        value: f32,
    },
}

impl std::fmt::Display for ParamError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Unknown(n) => write!(f, "There is no parameter '{n}'."),
            Self::Range { name, value, min, max } => write!(f, "{name}: {value} is not between {min} and {max}."),
            Self::NotWhole { name, value } => write!(f, "{name}: {value} is not a whole number."),
        }
    }
}
impl std::error::Error for ParamError {}

/// Checks a value for a parameter.
pub fn check(id: Id, value: f32) -> Result<(), ParamError> {
    let f = decode(id).0.family();
    // NaN is in no range, so it fails here too.
    if !(f.min..=f.max).contains(&value) {
        return Err(ParamError::Range {
            name: name(id),
            value,
            min: f.min,
            max: f.max,
        });
    }
    if f.kind != Kind::Float && value.fract() != 0.0 {
        return Err(ParamError::NotWhole { name: name(id), value });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_id_has_a_unique_name_that_leads_back() {
        assert!(count() < usize::from(Id::MAX));
        assert_eq!(NAMES.len(), count());
        for id in 0..count() as Id {
            assert_eq!(find(&name(id)), Some(id), "{}", name(id));
            let (p, index) = decode(id);
            assert_eq!(p.id(&index[..p.family().dims.len()]), id);
        }
    }

    #[test]
    fn defaults_are_valid() {
        for id in 0..count() as Id {
            check(id, decode(id).0.family().default).unwrap();
        }
    }

    #[test]
    fn names_as_people_write_them() {
        assert_eq!(find("strip[0].gain"), Some(P::StripGain.id(&[0])));
        assert_eq!(find("Strip[7].B3"), Some(P::StripBus.id(&[7, 7])));
        assert_eq!(find("Strip[5].MC"), Some(P::StripMc.id(&[5])));
        assert_eq!(find("Strip[4].MC"), None);
        assert_eq!(find("Bus[7].EQ.channel[7].cell[5].q"), Some(P::BusCellQ.id(&[7, 7, 5])));
        assert_eq!(find_mode("Bus[2].mode.LFEOnly"), Some((P::BusMode.id(&[2]), 12.0)));
        assert_eq!(find_mode("Strip[2].Gain.Amix"), None);
        let vban = find("vban.Enable").unwrap();
        assert_eq!(vban, P::VbanEnable.id(&[]));
        assert_eq!(P::VbanEnable.family().default, 0.0);
    }

    #[test]
    fn values_are_checked() {
        let g = P::StripGain.id(&[0]);
        assert!(check(g, 12.0).is_ok());
        assert_eq!(
            check(g, 12.5).unwrap_err().to_string(),
            "Strip[0].Gain: 12.5 is not between -60 and 12."
        );
        assert!(check(g, f32::NAN).is_err());
        assert!(check(P::StripMute.id(&[0]), 0.5).is_err());
    }
}
