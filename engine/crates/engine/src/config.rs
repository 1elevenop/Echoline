//! Which device belongs to which strip and bus, and the settings file.

use crate::graph::VBAN_STREAMS;
use crate::recorder::{check_folder, check_prefix};
use echoline_mixer::State;
use echoline_vban::StreamName;
use serde_json::{Map, Value, json};
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

const FILE_KIND: &str = "echoline-engine";
const FILE_VERSION: u64 = 1;
/// Slots 0-7 are strips, 8-15 are buses.
pub const SLOTS: usize = 16;
pub const FIRST_BUS: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceChoice {
    pub id: String,
    pub exclusive: bool,
    /// Wanted period; `None` = the shortest the device allows.
    pub period_ms: Option<f32>,
    /// True for an ASIO driver on `Bus[0]` (A1).
    pub asio: bool,
    /// Wanted ASIO sample rate in Hz (`None` = driver's current/preferred).
    pub rate: Option<u32>,
    /// Wanted ASIO buffer size in frames (`None` = driver's preferred).
    pub frames: Option<u32>,
}

pub type Devices = [Option<DeviceChoice>; SLOTS];

pub fn slot_name(slot: usize) -> String {
    if slot < FIRST_BUS {
        format!("Strip[{slot}]")
    } else {
        format!("Bus[{}]", slot - FIRST_BUS)
    }
}

pub fn find_slot(name: &str) -> Option<usize> {
    (0..SLOTS).find(|&i| slot_name(i).eq_ignore_ascii_case(name))
}

impl DeviceChoice {
    pub fn to_json(&self) -> Value {
        if self.asio {
            let mut v = json!({ "id": self.id, "asio": true });
            if let Some(r) = self.rate {
                v["rate"] = json!(r);
            }
            if let Some(f) = self.frames {
                v["frames"] = json!(f);
            }
            v
        } else {
            json!({ "id": self.id, "exclusive": self.exclusive, "periodMs": self.period_ms })
        }
    }

    pub fn from_json(v: &Value) -> Result<Self, String> {
        let id = v.get("id").and_then(Value::as_str).ok_or("The device has no id.")?;
        if id.is_empty() || id.len() > 1000 {
            return Err("The device id is not valid.".into());
        }
        let asio = match v.get("asio") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("asio must be true or false.".into()),
        };
        let exclusive = match v.get("exclusive") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("exclusive must be true or false.".into()),
        };
        let period_ms = match v.get("periodMs") {
            None | Some(Value::Null) => None,
            Some(p) => Some(
                p.as_f64()
                    .filter(|p| (0.5..=100.0).contains(p))
                    .ok_or("periodMs must be between 0.5 and 100.")? as f32,
            ),
        };
        let rate = match v.get("rate") {
            None | Some(Value::Null) => None,
            Some(r) => Some(
                r.as_u64()
                    .filter(|r| (8_000..=384_000).contains(r))
                    .ok_or("rate must be between 8000 and 384000.")? as u32,
            ),
        };
        let frames = match v.get("frames") {
            None | Some(Value::Null) => None,
            Some(f) => Some(
                f.as_u64()
                    .filter(|f| (16..=8192).contains(f))
                    .ok_or("frames must be between 16 and 8192.")? as u32,
            ),
        };
        Ok(Self {
            id: id.into(),
            exclusive,
            period_ms,
            asio,
            rate,
            frames,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VbanEndpoint {
    pub name: String,
    pub ip: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VbanSaved {
    pub instreams: [VbanEndpoint; VBAN_STREAMS],
    pub outstreams: [VbanEndpoint; VBAN_STREAMS],
}

pub fn check_vban_name(v: &Value) -> Result<String, String> {
    let s = v.as_str().ok_or("VBAN stream name must be text.")?.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    StreamName::new(s)
        .map(|n| n.as_str().to_string())
        .map_err(|_| "VBAN stream name must be 1 to 16 ASCII characters.".to_string())
}

pub fn check_vban_ip(v: &Value) -> Result<String, String> {
    let s = v.as_str().ok_or("VBAN IP address must be text.")?.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    s.parse::<IpAddr>()
        .map(|ip| ip.to_string())
        .map_err(|_| format!("'{s}' is not a valid IP address."))
}

/// Incoming filters use literal addresses. Only outgoing streams resolve DNS names.
pub fn check_vban_destination(v: &Value) -> Result<String, String> {
    if let Ok(ip) = check_vban_ip(v) {
        return Ok(ip);
    }
    let host = v.as_str().ok_or("Expected a destination host.")?.trim();
    if host.len() > 253
        || !host.bytes().any(|c| c.is_ascii_alphabetic())
        || !host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err("Invalid destination host name.".into());
    }
    Ok(host.to_ascii_lowercase())
}

impl VbanSaved {
    fn is_empty(&self) -> bool {
        self.instreams
            .iter()
            .chain(&self.outstreams)
            .all(|e| e.name.is_empty() && e.ip.is_empty())
    }

    fn to_json(&self) -> Value {
        let pack = |list: &[VbanEndpoint; VBAN_STREAMS]| -> Map<String, Value> {
            list.iter()
                .enumerate()
                .filter(|(_, e)| !e.name.is_empty() || !e.ip.is_empty())
                .map(|(i, e)| (i.to_string(), json!({ "name": e.name, "ip": e.ip })))
                .collect()
        };
        json!({
            "instreams": pack(&self.instreams),
            "outstreams": pack(&self.outstreams),
        })
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let mut out = Self::default();
        let obj = v.as_object().ok_or("'vban' must be an object.")?;
        for (key, target) in [("instreams", &mut out.instreams), ("outstreams", &mut out.outstreams)] {
            if let Some(entries) = obj.get(key) {
                let entries = entries
                    .as_object()
                    .ok_or_else(|| format!("'vban.{key}' must be an object."))?;
                for (idx_str, item) in entries {
                    let idx: usize = idx_str
                        .parse()
                        .ok()
                        .filter(|&i| i < VBAN_STREAMS)
                        .ok_or_else(|| format!("Invalid VBAN stream index '{idx_str}'."))?;
                    let item = item.as_object().ok_or("VBAN stream entry must be an object.")?;
                    let name = match item.get("name") {
                        Some(n) => check_vban_name(n)?,
                        None => String::new(),
                    };
                    let ip = match item.get("ip") {
                        Some(i) if key == "outstreams" => check_vban_destination(i)?,
                        Some(i) => check_vban_ip(i)?,
                        None => String::new(),
                    };
                    target[idx] = VbanEndpoint { name, ip };
                }
            }
        }
        Ok(out)
    }
}

/// Everything the engine remembers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub state: State,
    pub devices: Devices,
    /// Where the recorder puts its files; `None` = the default folder.
    pub record_folder: Option<PathBuf>,
    /// Text placed before the date in recording file names.
    pub record_prefix: Option<String>,
    pub vban: VbanSaved,
}

impl Saved {
    pub fn to_json(&self) -> String {
        let mixer: Value = serde_json::from_str(&self.state.to_json()).expect("our own JSON");
        let devices: Map<String, Value> = self
            .devices
            .iter()
            .enumerate()
            .filter_map(|(i, d)| d.as_ref().map(|d| (slot_name(i), d.to_json())))
            .collect();
        let mut v = json!({ "kind": FILE_KIND, "version": FILE_VERSION, "devices": devices, "mixer": mixer });
        let mut rec = Map::new();
        if let Some(f) = &self.record_folder {
            rec.insert("folder".into(), json!(f.to_string_lossy()));
        }
        if let Some(p) = &self.record_prefix {
            rec.insert("prefix".into(), json!(p));
        }
        if !rec.is_empty() {
            v["recorder"] = Value::Object(rec);
        }
        if !self.vban.is_empty() {
            v["vban"] = self.vban.to_json();
        }
        serde_json::to_string_pretty(&v).expect("plain JSON values")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("The settings file is damaged: {e}"))?;
        if v.get("kind").and_then(Value::as_str) != Some(FILE_KIND) {
            return Err("This is not an Echoline engine settings file.".into());
        }
        if v.get("version").and_then(Value::as_u64) != Some(FILE_VERSION) {
            return Err("The settings file is from another Echoline version.".into());
        }
        let mut devices = Devices::default();
        for (name, d) in v.get("devices").and_then(Value::as_object).into_iter().flatten() {
            let slot = find_slot(name).ok_or_else(|| format!("There is no '{name}'."))?;
            let choice = DeviceChoice::from_json(d)?;
            if choice.asio && slot != FIRST_BUS {
                return Err("Only Bus[0] (A1) can use an ASIO device.".into());
            }
            devices[slot] = Some(choice);
        }
        let mixer = v.get("mixer").ok_or("The settings file has no mixer settings.")?;
        let state = State::from_json(&mixer.to_string()).map_err(|e| e.to_string())?;
        let record_folder = match v.pointer("/recorder/folder") {
            Some(f) => check_folder(f)?,
            None => None,
        };
        let record_prefix = match v.pointer("/recorder/prefix") {
            Some(p) => check_prefix(p)?,
            None => None,
        };
        let vban = match v.get("vban") {
            Some(vb) => VbanSaved::from_json(vb)?,
            None => VbanSaved::default(),
        };
        Ok(Self {
            state,
            devices,
            record_folder,
            record_prefix,
            vban,
        })
    }
}

/// Marks which ASIO driver is currently open so a crash inside a third-party DLL keeps it from
/// opening automatically at the next start.
pub struct CrashMarker {
    path: Option<PathBuf>,
}

impl CrashMarker {
    pub fn new(folder: &Path) -> Self {
        Self {
            path: Some(folder.join("asio.active")),
        }
    }

    pub fn none() -> Self {
        Self { path: None }
    }

    pub fn read(&self) -> Option<String> {
        let p = self.path.as_ref()?;
        fs::read_to_string(p)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn mark(&self, id: &str) -> io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        if let Some(folder) = p.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut f = File::create(p)?;
        f.write_all(id.as_bytes())?;
        f.sync_all()
    }

    pub fn clear(&self) {
        if let Some(p) = &self.path {
            let _ = fs::remove_file(p);
        }
    }
}

pub struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    pub fn new(folder: &Path) -> Self {
        Self {
            path: folder.join("mixer.json"),
        }
    }

    /// Reads the settings. A file that cannot be read is kept next to the new one as
    /// `mixer.bad.json`; the text says what was wrong.
    pub fn load(&self) -> (Saved, Option<String>) {
        let error = match fs::read_to_string(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Saved::default(), None),
            Err(e) => e.to_string(),
            Ok(text) => match Saved::from_json(&text) {
                Ok(s) => return (s, None),
                Err(e) => e,
            },
        };
        let _ = fs::rename(&self.path, self.path.with_file_name("mixer.bad.json"));
        (Saved::default(), Some(error))
    }

    /// Writes a new file and then swaps it in, so a crash leaves the old or the new settings,
    /// never half a file.
    pub fn save(&self, s: &Saved) -> io::Result<()> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = self.path.with_file_name("mixer.new.json");
        let mut f = File::create(&new)?;
        f.write_all(s.to_json().as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&new, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_loads_and_survives_a_damaged_file() {
        let dir = std::env::temp_dir().join(format!("echoline-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let f = SettingsFile::new(&dir);
        assert_eq!(f.load(), (Saved::default(), None));
        let mut s = Saved::default();
        s.devices[9] = Some(DeviceChoice {
            id: "{0.0.0}.{x}".into(),
            exclusive: true,
            period_ms: Some(3.0),
            ..Default::default()
        });
        s.devices[FIRST_BUS] = Some(DeviceChoice {
            id: "{11111111-2222-3333-4444-555555555555}".into(),
            asio: true,
            rate: Some(96000),
            frames: Some(128),
            ..Default::default()
        });
        s.state.strip_labels[0] = "Mic".into();
        s.record_prefix = Some("Show".into());
        f.save(&s).unwrap();
        assert_eq!(f.load(), (s, None));
        let bad_slot = json!({
            "kind": FILE_KIND,
            "version": FILE_VERSION,
            "devices": { "Strip[0]": { "id": "x", "asio": true } },
            "mixer": State::default().to_json().parse::<Value>().unwrap()
        });
        assert!(Saved::from_json(&bad_slot.to_string()).is_err());
        fs::write(dir.join("mixer.json"), "{ half").unwrap();
        let (s, error) = f.load();
        assert_eq!(s, Saved::default());
        assert!(error.unwrap().contains("damaged"));
        assert!(dir.join("mixer.bad.json").exists());
        let marker = CrashMarker::new(&dir);
        assert_eq!(marker.read(), None);
        marker.mark("{abc}").unwrap();
        assert_eq!(marker.read().as_deref(), Some("{abc}"));
        marker.clear();
        assert_eq!(marker.read(), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slots() {
        assert_eq!(find_slot("strip[7]"), Some(7));
        assert_eq!(find_slot("Bus[0]"), Some(8));
        assert_eq!(find_slot("Bus[8]"), None);
    }
}
