//! The settings of the whole mixer, with save and load as JSON.

use crate::params::{self, Id, Kind, P, ParamError};
use crate::{BUSES, HARDWARE_STRIPS, STRIPS};
use serde_json::{Map, Value, json};

/// Raised when an older Echoline could not read the file correctly.
pub const FILE_VERSION: u64 = 1;
const FILE_KIND: &str = "echoline-mixer";
const MAX_LABEL: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    values: Vec<f32>,
    /// The A/B memories that are not in use, at the ids of the parameters that have one.
    other: Vec<f32>,
    pub strip_labels: [String; STRIPS],
    pub bus_labels: [String; BUSES],
}

#[derive(Clone, Debug, PartialEq)]
pub enum LoadError {
    NotJson(String),
    NotMixer,
    Newer(u64),
    Param(ParamError),
    Bad(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::NotJson(e) => write!(f, "The settings file is damaged: {e}"),
            Self::NotMixer => write!(f, "This is not an Echoline mixer settings file."),
            Self::Newer(v) => {
                write!(
                    f,
                    "The settings file is from a newer Echoline (format {v}). Update Echoline to open it."
                )
            }
            Self::Param(e) => write!(f, "The settings file has a wrong value. {e}"),
            Self::Bad(e) => write!(f, "The settings file has a wrong entry: {e}"),
        }
    }
}
impl std::error::Error for LoadError {}

/// The A/B switch that a parameter belongs to: it exists twice, and the switch swaps the two.
fn memory_of(p: P) -> Option<P> {
    use P::*;
    match p {
        StripCellOn | StripCellType | StripCellF | StripCellGain | StripCellQ => Some(StripEqAb),
        BusTrim | BusDelay | BusCellOn | BusCellType | BusCellF | BusCellGain | BusCellQ => Some(BusEqAb),
        ReverbPreset | ReverbDry | ReverbWet | ReverbPre | ReverbEarly | ReverbDecay | ReverbEqF | ReverbEqGain
        | ReverbEqQ => Some(ReverbAb),
        DelayDry | DelayWet | DelayPre | DelayFeedback | DelayTempo | DelayRatio | TapOn | TapTime | TapGain
        | TapPan | TapLowPass | TapHighPass => Some(DelayAb),
        _ => None,
    }
}

/// Settings of the 5-band compressor that "Link" moves together.
fn is_linked(p: P) -> bool {
    use P::*;
    matches!(
        p,
        C5BandOn | C5GainIn | C5GainOut | C5Ratio | C5Threshold | C5Attack | C5Release | C5Knee | C5Limit | C5Speed
    )
}

impl Default for State {
    fn default() -> Self {
        let values: Vec<f32> = (0..params::count() as Id)
            .map(|id| params::decode(id).0.family().default)
            .collect();
        let mut s = Self {
            other: values.clone(),
            values,
            strip_labels: Default::default(),
            bus_labels: Default::default(),
        };
        // A new mixer makes sound: every strip and the player play on the main output.
        for i in 0..STRIPS {
            s.values[usize::from(P::StripBus.id(&[i, 0]))] = 1.0;
            s.values[usize::from(P::VbanInRoute.id(&[i]))] = i as f32;
            s.values[usize::from(P::VbanOutRoute.id(&[i]))] = i as f32;
        }
        s.values[usize::from(P::RecBus.id(&[0]))] = 1.0;
        // Default ASIO patch: hardware strips take inputs 1-10; A1 takes outputs 1-8.
        for n in 0..(HARDWARE_STRIPS * 2) {
            let id = usize::from(P::PatchAsio.id(&[n]));
            s.values[id] = (n + 1) as f32;
            s.other[id] = (n + 1) as f32;
        }
        for c in 0..8 {
            let id = usize::from(P::PatchOutA1.id(&[c]));
            s.values[id] = (c + 1) as f32;
            s.other[id] = (c + 1) as f32;
        }
        // Six useful starting points across the hearing range.
        for (p, n, channels) in [(P::StripCellF, HARDWARE_STRIPS, 2), (P::BusCellF, BUSES, 8)] {
            for i in 0..n {
                for c in 0..channels {
                    for (k, f) in [60.0, 200.0, 600.0, 2000.0, 6000.0, 12000.0].into_iter().enumerate() {
                        let id = usize::from(p.id(&[i, c, k]));
                        s.values[id] = f;
                        s.other[id] = f;
                    }
                }
            }
        }
        for (p, starts) in [
            (P::ReverbEqF, &[150.0, 1000.0, 6000.0][..]),
            (P::ReverbEqQ, &[0.707, 1.0, 0.707]),
            (P::TapOn, &[1.0, 1.0]),
            (
                P::TapTime,
                &[250.0, 500.0, 750.0, 1000.0, 1250.0, 1500.0, 1750.0, 2000.0],
            ),
            (P::TapGain, &[-3.0, -6.0, -9.0, -12.0, -15.0, -18.0, -21.0, -24.0]),
            (P::C5Cross, &[100.0, 500.0, 2000.0, 7000.0]),
        ] {
            for (k, &v) in starts.iter().enumerate() {
                let id = usize::from(p.id(&[k]));
                s.values[id] = v;
                s.other[id] = v;
            }
        }
        s
    }
}

impl State {
    pub fn get(&self, id: Id) -> f32 {
        self.values[usize::from(id)]
    }

    /// Sets one parameter and calls `changed` for every value that is now different. One control
    /// can move others: the simple compressor and gate knobs set the details, and A/B swaps the
    /// whole EQ.
    pub fn set(&mut self, id: Id, value: f32, mut changed: impl FnMut(Id, f32)) -> Result<(), ParamError> {
        params::check(id, value)?;
        let old = self.get(id);
        self.put(id, value, &mut changed);
        let (p, [i, ..]) = params::decode(id);
        match p {
            P::StripComp => self.comp_knob(i, value, &mut changed),
            P::StripGate => self.gate_knob(i, value, &mut changed),
            P::StripColorX => self.put(P::StripColor.id(&[i]), value * 12.0, &mut changed),
            P::StripColor => self.put(P::StripColorX.id(&[i]), value / 12.0, &mut changed),
            P::StripFxX | P::StripFxY => {
                let x = self.get(P::StripFxX.id(&[i])) + 0.5;
                let wet = self.get(P::StripFxY.id(&[i]));
                self.put(P::StripChorus.id(&[i]), wet * (1.0 - x), &mut changed);
                self.put(P::StripPhaser.id(&[i]), wet * x, &mut changed);
            }
            P::PitchRecall => {
                let preset = [
                    [0.0, 0.0, 0.0, 0.0],
                    [-3.0, -3.0, -2.0, -1.0],
                    [3.0, 2.0, 3.0, 4.0],
                    [-7.0, -5.0, -5.0, -4.0],
                    [7.0, 6.0, 4.0, 5.0],
                    [-12.0, -8.0, -6.0, -4.0],
                    [12.0, 8.0, 7.0, 6.0],
                    [0.0, -5.0, 5.0, 7.0],
                ][value as usize];
                for (p, v) in [P::PitchShift, P::PitchLow, P::PitchMid, P::PitchHigh]
                    .into_iter()
                    .zip(preset)
                {
                    self.put(p.id(&[i]), v, &mut changed);
                }
            }
            P::StripEqAb | P::BusEqAb | P::ReverbAb | P::DelayAb if old != value => {
                let by_index = matches!(p, P::StripEqAb | P::BusEqAb);
                for id in 0..self.values.len() as Id {
                    let (q, [j, ..]) = params::decode(id);
                    if memory_of(q) == Some(p) && (!by_index || j == i) {
                        let n = usize::from(id);
                        let other = std::mem::replace(&mut self.other[n], self.values[n]);
                        self.put(id, other, &mut changed);
                    }
                }
            }
            // A new tempo keeps the rhythm: every tap moves with it.
            P::DelayTempo if self.get(P::DelayAutoFit.id(&[])) != 0.0 => {
                for k in 0..8 {
                    let id = P::TapTime.id(&[k]);
                    let ms = self.get(id) * old / value;
                    self.put(id, ms.min(P::TapTime.family().max), &mut changed);
                }
            }
            p if is_linked(p) => {
                let link = self.get(P::C5Link.id(&[]));
                let f = p.family();
                for k in (0..5).filter(|&k| k != i && link != 0.0) {
                    let id = p.id(&[k]);
                    let v = if link == 1.0 || f.kind == Kind::Bool {
                        value
                    } else {
                        self.get(id) + value - old
                    };
                    self.put(id, v.clamp(f.min, f.max), &mut changed);
                }
            }
            // A1 can play only one other bus.
            P::BusMonitor if value != 0.0 => {
                for k in (1..BUSES).filter(|&k| k != i) {
                    self.put(P::BusMonitor.id(&[k]), 0.0, &mut changed);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn put(&mut self, id: Id, value: f32, changed: &mut impl FnMut(Id, f32)) {
        let v = &mut self.values[usize::from(id)];
        if *v != value {
            *v = value;
            changed(id, value);
        }
    }

    /// 0 = off, 10 = strong. Turning the knob resets the detailed settings.
    /// First values; step 14.3 tunes them by ear.
    fn comp_knob(&mut self, i: usize, k: f32, changed: &mut impl FnMut(Id, f32)) {
        for (p, v) in [
            (P::CompGainIn, 0.0),
            (P::CompGainOut, 0.0),
            (P::CompRatio, 1.0 + 0.4 * k),
            (P::CompThreshold, -10.0 - 2.0 * k),
            (P::CompAttack, 10.0),
            (P::CompRelease, 100.0),
            (P::CompKnee, 0.5),
            (P::CompMakeUp, 1.0),
        ] {
            self.put(p.id(&[i]), v, changed);
        }
    }

    /// 0 = off, 10 = closes at -20 dB. First values; step 14.4 tunes them by ear.
    fn gate_knob(&mut self, i: usize, k: f32, changed: &mut impl FnMut(Id, f32)) {
        for (p, v) in [
            (P::GateThreshold, -60.0 + 4.0 * k),
            (P::GateDamping, -60.0),
            (P::GateSidechain, 0.0),
            (P::GateAttack, 1.0),
            (P::GateHold, 100.0),
            (P::GateRelease, 200.0),
        ] {
            self.put(p.id(&[i]), v, changed);
        }
    }

    /// Only values that differ from a new mixer are written, so files are short and readable.
    pub fn to_json(&self) -> String {
        let new = Self::default();
        let diff = |values: &[f32], new: &[f32], cells_only: bool| -> Map<String, Value> {
            (0..values.len() as Id)
                .filter(|&id| !cells_only || memory_of(params::decode(id).0).is_some())
                // After a restart, A1 must play its own mix again.
                .filter(|&id| params::decode(id).0 != P::BusMonitor)
                .filter(|&id| values[usize::from(id)] != new[usize::from(id)])
                .map(|id| (params::name(id), number(values[usize::from(id)])))
                .collect()
        };
        let labels: Map<String, Value> = self
            .strip_labels
            .iter()
            .enumerate()
            .map(|(i, l)| (format!("Strip[{i}]"), l))
            .chain(
                self.bus_labels
                    .iter()
                    .enumerate()
                    .map(|(i, l)| (format!("Bus[{i}]"), l)),
            )
            .filter(|(_, l)| !l.is_empty())
            .map(|(k, l)| (k, json!(l)))
            .collect();
        let v = json!({
            "kind": FILE_KIND,
            "version": FILE_VERSION,
            "labels": labels,
            "params": diff(&self.values, &new.values, false),
            "other": diff(&self.other, &new.other, true),
        });
        serde_json::to_string_pretty(&v).expect("plain JSON values")
    }

    /// A scene recalls the mix and both EQ memories. Local device patches, the
    /// monitor, file transports and network state belong to the running session.
    pub fn scene(&self) -> Value {
        let mut value: Value = serde_json::from_str(&self.to_json()).expect("mixer JSON");
        for key in ["params", "other"] {
            value[key].as_object_mut().unwrap().retain(|name, _| scene_field(name));
        }
        value
    }

    pub fn recall_scene(&self, scene: &Value) -> Result<Self, LoadError> {
        let mut state = Self::from_json(&scene.to_string())?;
        for key in ["params", "other"] {
            for name in object(scene, key)?.keys() {
                if !scene_field(name) {
                    return Err(LoadError::Bad(name.clone()));
                }
            }
        }
        for id in 0..params::count() as Id {
            if !scene_field(&params::name(id)) {
                state.values[id as usize] = self.values[id as usize];
                state.other[id as usize] = self.other[id as usize];
            }
        }
        Ok(state)
    }

    /// Reads a file made by [`State::to_json`]. On any error nothing is changed: the caller keeps its state.
    pub fn from_json(text: &str) -> Result<Self, LoadError> {
        let v: Value = serde_json::from_str(text).map_err(|e| LoadError::NotJson(e.to_string()))?;
        if v.get("kind").and_then(Value::as_str) != Some(FILE_KIND) {
            return Err(LoadError::NotMixer);
        }
        match v.get("version").and_then(Value::as_u64) {
            Some(1..=FILE_VERSION) => {}
            Some(newer @ FILE_VERSION..) => return Err(LoadError::Newer(newer)),
            _ => return Err(LoadError::Bad("version".into())),
        }
        let mut s = Self::default();
        for (key, cells_only) in [("params", false), ("other", true)] {
            for (name, value) in object(&v, key)? {
                let id = params::find(name).ok_or_else(|| LoadError::Param(ParamError::Unknown(name.clone())))?;
                if cells_only && !memory_of(params::decode(id).0).is_some() {
                    return Err(LoadError::Bad(name.clone()));
                }
                let x = value.as_f64().ok_or_else(|| LoadError::Bad(name.clone()))? as f32;
                params::check(id, x).map_err(LoadError::Param)?;
                let to = if cells_only { &mut s.other } else { &mut s.values };
                to[usize::from(id)] = x;
            }
        }
        for (name, value) in object(&v, "labels")? {
            let bad = || LoadError::Bad(name.clone());
            let (what, i) = name.strip_suffix(']').and_then(|n| n.split_once('[')).ok_or_else(bad)?;
            let i: usize = i.parse().map_err(|_| bad())?;
            let slot = match what {
                "Strip" => s.strip_labels.get_mut(i),
                "Bus" => s.bus_labels.get_mut(i),
                _ => None,
            };
            let label = value.as_str().ok_or_else(bad)?;
            *slot.ok_or_else(bad)? = clean_label(label);
        }
        Ok(s)
    }

    /// Every value that differs from `old`.
    pub fn changes_from(&self, old: &Self) -> impl Iterator<Item = (Id, f32)> {
        let old = old.values.clone();
        self.values
            .iter()
            .copied()
            .enumerate()
            .filter(move |(i, v)| old[*i] != *v)
            .map(|(i, v)| (i as Id, v))
    }
}

/// The shortest decimal that reads back as the same f32 (0.1, not 0.10000000149).
fn scene_field(name: &str) -> bool {
    (name.starts_with("Strip[")
        || name.starts_with("Bus[")
        || name.starts_with("Fx.")
        || name.starts_with("Option.LimType")
        || name.starts_with("Patch.composite[")
        || name.starts_with("Patch.insert[")
        || matches!(
            name,
            "Option.InternalFx" | "Option.OutLimiter" | "Patch.PostFaderComposite" | "Patch.PostFxInsert"
        ))
        && !name.ends_with(".Monitor")
}

fn number(x: f32) -> Value {
    json!(x.to_string().parse::<f64>().expect("a number"))
}

pub(crate) fn clean_label(label: &str) -> String {
    label.chars().filter(|c| !c.is_control()).take(MAX_LABEL).collect()
}

fn object<'a>(v: &'a Value, key: &str) -> Result<&'a Map<String, Value>, LoadError> {
    v.get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| LoadError::Bad(key.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(s: &mut State, name: &str, v: f32) -> Vec<(String, f32)> {
        let mut out = vec![];
        s.set(params::find(name).unwrap(), v, |id, v| out.push((params::name(id), v)))
            .unwrap();
        out
    }
    fn get(s: &State, name: &str) -> f32 {
        s.get(params::find(name).unwrap())
    }

    #[test]
    fn scene_round_trip_restores_the_mix_and_keeps_session_settings() {
        let mut live = State::default();
        for (name, v) in [
            ("Strip[0].Gain", -7.5),
            ("Strip[0].Mute", 1.0),
            ("Strip[0].A2", 1.0),
            ("Strip[0].GainLayer[1]", -5.0),
            ("Strip[0].EQ.AB", 1.0),
            ("Strip[0].EQ.channel[1].cell[2].on", 1.0),
            ("Strip[0].EQ.channel[1].cell[2].f", 2500.0),
            ("Strip[0].EQ.channel[1].cell[2].gain", 4.5),
            ("Strip[0].EQ.channel[1].cell[2].q", 2.0),
            ("Strip[1].Limit", -6.0),
            ("Strip[1].Comp", 6.0),
            ("Bus[0].Gain", -4.0),
            ("Bus[0].mode", 6.0),
            ("Bus[1].EQ.channel[7].cell[5].gain", -5.0),
            ("Bus[1].EQ.AB", 1.0),
            ("Bus[2].Limit", -3.0),
            ("Fx.Reverb.Preset", 4.0),
            ("Fx.Delay.Tap[2].Time", 375.0),
            ("Fx.C5.Band[1].Threshold", -18.0),
            ("Patch.composite[3]", 9.0),
            ("Patch.insert[2]", 1.0),
            ("Option.LimTypeIn[4]", 1.0),
            ("Option.LimTypeOut[6]", 1.0),
            ("Option.InternalFx", 1.0),
            ("Option.OutLimiter", 0.0),
            ("Patch.PostFaderComposite", 1.0),
            ("Patch.PostFxInsert", 1.0),
        ] {
            set(&mut live, name, v);
        }
        live.strip_labels[2] = "Guest".into();
        live.bus_labels[5] = "Discord".into();
        // Session settings a scene never carries.
        for (name, v) in [
            ("Recorder.kbps", 256.0),
            ("vban.Enable", 1.0),
            ("vban.instream[0].port", 7000.0),
            ("Option.RemoteGainLimit", 1.0),
            ("Patch.asio[0]", 3.0),
            ("Bus[1].Monitor", 1.0),
        ] {
            set(&mut live, name, v);
        }

        let scene = live.scene();
        for absent in [
            "Recorder.kbps",
            "vban.Enable",
            "vban.instream[0].port",
            "Option.RemoteGainLimit",
            "Patch.asio[0]",
            "Bus[1].Monitor",
        ] {
            assert!(scene["params"].get(absent).is_none(), "{absent} must not be in a scene");
        }

        // Both the mix and the session change after the scene was stored.
        let mut changed = live.clone();
        for (name, v) in [
            ("Strip[0].Gain", 3.0),
            ("Strip[0].Mute", 0.0),
            ("Strip[0].EQ.channel[1].cell[2].gain", -9.0),
            ("Bus[0].mode", 0.0),
            ("Fx.Reverb.Preset", 20.0),
            ("Patch.composite[3]", 1.0),
            ("Option.LimTypeIn[4]", 0.0),
            ("Recorder.kbps", 320.0),
            ("vban.instream[0].port", 7010.0),
            ("Option.RemoteGainLimit", 0.0),
            ("Patch.asio[0]", 5.0),
            ("Bus[1].Monitor", 0.0),
        ] {
            set(&mut changed, name, v);
        }
        changed.strip_labels[2] = "Other".into();

        let recalled = changed.recall_scene(&scene).unwrap();
        for id in 0..params::count() as Id {
            let name = params::name(id);
            let want = if scene_field(&name) {
                live.values[usize::from(id)]
            } else {
                changed.values[usize::from(id)]
            };
            assert_eq!(recalled.values[usize::from(id)], want, "{name}");
        }
        assert_eq!(recalled.strip_labels[2], "Guest");
        assert_eq!(recalled.bus_labels[5], "Discord");
        assert_eq!(recalled.scene(), scene);
    }

    #[test]
    fn a_scene_refuses_settings_it_does_not_carry() {
        let mut s = State::default();
        set(&mut s, "Strip[0].Gain", -3.0);
        let good = s.scene();
        for name in [
            "Recorder.kbps",
            "Option.RemoteGainLimit",
            "vban.Enable",
            "Bus[1].Monitor",
            "Patch.asio[0]",
        ] {
            let mut bad = good.clone();
            bad["params"].as_object_mut().unwrap().insert(name.into(), json!(1));
            let err = s.recall_scene(&bad).unwrap_err();
            assert!(err.to_string().contains(name), "{name}: {err}");
        }
    }

    #[test]
    fn saves_and_loads_everything() {
        let mut s = State::default();
        for id in 0..params::count() as Id {
            let f = params::decode(id).0.family();
            let v = if f.kind == params::Kind::Float {
                f.min + (f.max - f.min) * 0.3
            } else {
                f.max
            };
            s.set(id, v, |_, _| {}).unwrap();
        }
        set(&mut s, "Bus[7].Monitor", 0.0); // the only setting that is not saved
        s.strip_labels[0] = "Mic \"1\" é".into();
        s.bus_labels[7] = "OBS".into();
        let text = s.to_json();
        assert_eq!(State::from_json(&text).unwrap(), s);
    }

    #[test]
    fn files_are_short_and_readable() {
        let mut s = State::default();
        set(&mut s, "Strip[0].Gain", -3.1);
        let text = s.to_json();
        assert!(text.contains("\"Strip[0].Gain\": -3.1\n"), "{text}");
        assert!(text.len() < 200, "{text}");
    }

    #[test]
    fn bad_files_give_a_clear_error() {
        let err = |t: &str| State::from_json(t).unwrap_err().to_string();
        assert!(err("{\"kind\":").contains("damaged"));
        assert!(err("[]").contains("not an Echoline"));
        assert!(err("{}").contains("not an Echoline"));
        let file = |version: u32, params: &str| {
            format!(
                r#"{{"kind":"echoline-mixer","version":{version},"labels":{{}},"params":{{{params}}},"other":{{}}}}"#
            )
        };
        assert!(err(&file(2, "")).contains("newer Echoline"));
        assert!(err(&file(0, "")).contains("version"));
        assert!(err(&file(1, r#""Strip[0].Gain": 99"#)).contains("not between"));
        assert!(err(&file(1, r#""Strip[0].Gain": "x""#)).contains("wrong entry"));
        assert!(err(&file(1, r#""Strip[9].Gain": 0"#)).contains("no parameter"));
        assert!(err(r#"{"kind":"echoline-mixer","version":1}"#).contains("params"));
        assert!(err(&file(1, "").replace(r#""labels":{}"#, r#""labels":{"Strip[8]":"x"}"#)).contains("Strip[8]"));
    }

    #[test]
    fn effects_pads_and_voice_presets_update_the_selected_input() {
        let mut s = State::default();
        set(&mut s, "Strip[3].Color_x", 0.25);
        assert_eq!(get(&s, "Strip[3].Color"), 3.0);
        set(&mut s, "Strip[3].fx_y", 0.8);
        set(&mut s, "Strip[3].fx_x", -0.5);
        assert_eq!(get(&s, "Strip[3].Chorus"), 0.8);
        assert_eq!(get(&s, "Strip[3].Phaser"), 0.0);
        set(&mut s, "Strip[3].Pitch.RecallPreset", 6.0);
        assert_eq!(get(&s, "Strip[3].Pitch.PitchValue"), 12.0);
        assert_eq!(get(&s, "Strip[0].Pitch.PitchValue"), 0.0);
        assert_eq!(get(&s, "Strip[2].Pan_y"), 0.5);
        assert_eq!(get(&s, "Strip[5].Pan_y"), 0.0);
    }

    #[test]
    fn simple_knobs_set_the_details() {
        let mut s = State::default();
        let c = set(&mut s, "Strip[1].Comp", 5.0);
        assert!(c.contains(&("Strip[1].Comp.Ratio".into(), 3.0)));
        assert_eq!(get(&s, "Strip[1].Comp.Threshold"), -20.0);
        assert_eq!(get(&s, "Strip[0].Comp.Ratio"), 1.0);
        set(&mut s, "Strip[1].Gate", 10.0);
        assert_eq!(get(&s, "Strip[1].Gate.Threshold"), -20.0);
        set(&mut s, "Strip[1].Comp", 0.0);
        assert_eq!(get(&s, "Strip[1].Comp.Ratio"), 1.0);
    }

    #[test]
    fn tempo_moves_the_taps_only_with_auto_fit() {
        let mut s = State::default();
        set(&mut s, "Fx.Delay.Tempo", 60.0);
        assert_eq!(get(&s, "Fx.Delay.Tap[0].Time"), 500.0);
        assert_eq!(get(&s, "Fx.Delay.Tap[7].Time"), 2000.0);
        set(&mut s, "Fx.Delay.AutoFit", 0.0);
        set(&mut s, "Fx.Delay.Tempo", 120.0);
        assert_eq!(get(&s, "Fx.Delay.Tap[0].Time"), 500.0);
    }

    #[test]
    fn linked_bands() {
        let mut s = State::default();
        set(&mut s, "Fx.C5.Band[1].Threshold", -30.0);
        assert_eq!(get(&s, "Fx.C5.Band[0].Threshold"), -24.0);
        set(&mut s, "Fx.C5.Link", 2.0);
        set(&mut s, "Fx.C5.Band[1].Threshold", -10.0);
        assert_eq!(get(&s, "Fx.C5.Band[0].Threshold"), -4.0);
        set(&mut s, "Fx.C5.Link", 1.0);
        set(&mut s, "Fx.C5.Band[4].Ratio", 5.0);
        assert_eq!(get(&s, "Fx.C5.Band[0].Ratio"), 5.0);
    }

    #[test]
    fn effect_memories() {
        let mut s = State::default();
        set(&mut s, "Fx.Reverb.Preset", 3.0);
        set(&mut s, "Fx.Reverb.AB", 1.0);
        assert_eq!(
            (get(&s, "Fx.Reverb.Preset"), get(&s, "Fx.Delay.Tap[0].Time")),
            (22.0, 250.0)
        );
        let mut s = State::from_json(&s.to_json()).unwrap();
        set(&mut s, "Fx.Reverb.AB", 0.0);
        assert_eq!(get(&s, "Fx.Reverb.Preset"), 3.0);
    }

    #[test]
    fn eq_a_and_b_are_separate() {
        let mut s = State::default();
        set(&mut s, "Bus[1].EQ.channel[0].cell[0].gain", 6.0);
        set(&mut s, "Bus[2].EQ.channel[0].cell[0].gain", 3.0);
        set(&mut s, "Bus[1].EQ.AB", 1.0);
        assert_eq!(get(&s, "Bus[1].EQ.channel[0].cell[0].gain"), 0.0);
        assert_eq!(get(&s, "Bus[2].EQ.channel[0].cell[0].gain"), 3.0);
        set(&mut s, "Bus[1].EQ.channel[0].cell[0].gain", -6.0);
        let mut s = State::from_json(&s.to_json()).unwrap();
        set(&mut s, "Bus[1].EQ.AB", 0.0);
        assert_eq!(get(&s, "Bus[1].EQ.channel[0].cell[0].gain"), 6.0);
        set(&mut s, "Bus[1].EQ.AB", 1.0);
        assert_eq!(get(&s, "Bus[1].EQ.channel[0].cell[0].gain"), -6.0);
    }
}
