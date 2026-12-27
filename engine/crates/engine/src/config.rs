//! Which device belongs to which strip and bus, and the settings file.

use crate::recorder::{check_folder, check_prefix};
use echoline_mixer::State;
use serde_json::{Map, Value, json};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const FILE_KIND: &str = "echoline-engine";
const FILE_VERSION: u64 = 1;
/// Slots 0-7 are strips, 8-15 are buses.
pub const SLOTS: usize = 16;
pub const FIRST_BUS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChoice {
    pub id: String,
    pub exclusive: bool,
    /// Wanted period; `None` = the shortest the device allows.
    pub period_ms: Option<f32>,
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
        json!({ "id": self.id, "exclusive": self.exclusive, "periodMs": self.period_ms })
    }

    pub fn from_json(v: &Value) -> Result<Self, String> {
        let id = v.get("id").and_then(Value::as_str).ok_or("The device has no id.")?;
        if id.is_empty() || id.len() > 1000 {
            return Err("The device id is not valid.".into());
        }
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
        Ok(Self {
            id: id.into(),
            exclusive,
            period_ms,
        })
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
            devices[slot] = Some(DeviceChoice::from_json(d)?);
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
        Ok(Self {
            state,
            devices,
            record_folder,
            record_prefix,
        })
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
        });
        s.state.strip_labels[0] = "Mic".into();
        s.record_prefix = Some("Show".into());
        f.save(&s).unwrap();
        assert_eq!(f.load(), (s, None));
        fs::write(dir.join("mixer.json"), "{ half").unwrap();
        let (s, error) = f.load();
        assert_eq!(s, Saved::default());
        assert!(error.unwrap().contains("damaged"));
        assert!(dir.join("mixer.bad.json").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slots() {
        assert_eq!(find_slot("strip[7]"), Some(7));
        assert_eq!(find_slot("Bus[0]"), Some(8));
        assert_eq!(find_slot("Bus[8]"), None);
    }
}
