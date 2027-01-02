//! Commands: one JSON object in, one JSON object out. `recorder` sets the folder and prefix
//! for new recordings, and `player` loads an audio file for playback; no command deletes or
//! modifies existing files.

use crate::VERSION;
use crate::config::{DeviceChoice, FIRST_BUS, Saved, check_vban_ip, check_vban_name, find_slot};
use crate::core::Engine;
use crate::graph::VBAN_STREAMS;
use crate::player::{Action as PlayAction, check_file, parse_goto};
use crate::recorder::{check_folder, check_prefix};
use serde_json::{Map, Value, json};

/// Longest request, in bytes. A full settings file fits.
pub const MAX_LINE: usize = 64 * 1024;
/// Raised when a request or answer changes so that an older app cannot use it.
pub const PROTOCOL: u32 = 1;

fn text<'a>(r: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    r.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("'{key}' must be a text."))
}

fn slot(r: &Map<String, Value>) -> Result<usize, String> {
    let name = text(r, "slot")?;
    find_slot(name).ok_or_else(|| format!("There is no '{name}'. Use Strip[0-7] or Bus[0-7]."))
}

/// Answers one line. Every problem becomes an answer with "ok": false.
pub fn answer(e: &Engine, line: &str) -> String {
    let r = if line.len() > MAX_LINE {
        Err("The request is too long.".into())
    } else {
        run(e, line)
    };
    match r {
        Ok(Value::Object(mut m)) => {
            m.insert("ok".into(), true.into());
            Value::Object(m)
        }
        Ok(_) => json!({ "ok": true }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
    .to_string()
}

fn run(e: &Engine, line: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("The request is not valid JSON: {e}"))?;
    let r = v.as_object().ok_or("The request must be a JSON object.")?;
    let verb = text(r, "verb")?;
    let fields: &[&str] = match verb {
        "version" | "devices" | "status" | "save" | "stop" => &[],
        "get" => &["name", "names"],
        "eq" => &["slot", "channel"],
        "set" => &["name", "value"],
        "fader" => &["name", "value"],
        "preset" => &["slot", "scope", "settings"],
        "scene" => &["mix"],
        "restart" => &[],
        "label" => &["slot", "text"],
        "open" => &["slot", "id", "exclusive", "periodMs", "asio", "rate", "frames"],
        "load" => &["settings"],
        "record" => &["action"],
        "recorder" => &["folder", "prefix"],
        "player" => &["file", "action", "goto"],
        "vban" => &["direction", "index", "name", "ip"],
        "vban-send" => &["index", "channel", "data"],
        "vban-receive" => &[],
        "asio" => &["action"],
        _ => return Err(format!("There is no command '{verb}'.")),
    };
    // A field we do not know is a mistake or from a newer app. Ignoring it would hide that.
    if let Some(k) = r.keys().find(|k| *k != "verb" && !fields.contains(&k.as_str())) {
        return Err(format!("'{verb}' has no field '{k}'."));
    }
    match verb {
        "version" => Ok(json!({ "protocol": PROTOCOL, "version": VERSION })),
        "status" => Ok(e.status()),
        "eq" => eq_curve(e, r),
        "devices" => devices(),
        "get" => {
            let c = e.shared().control();
            let value = |name: &str| {
                let v = c.get_by_name(name).map_err(|e| e.to_string())?;
                // The shortest number that means the same: 0.1, not 0.10000000149.
                Ok::<_, String>(json!(v.to_string().parse::<f64>().unwrap_or(0.0)))
            };
            let Some(names) = r.get("names") else {
                return Ok(json!({ "value": value(text(r, "name")?)? }));
            };
            let names = names.as_array().ok_or("'names' must be a list.")?;
            let values: Result<Vec<Value>, String> = names
                .iter()
                .map(|n| value(n.as_str().ok_or("'names' must contain texts.")?))
                .collect();
            Ok(json!({ "values": values? }))
        }
        "set" | "fader" => {
            let value = r
                .get("value")
                .and_then(Value::as_f64)
                .ok_or("'value' must be a number.")?;
            let name = text(r, "name")?;
            {
                let mut controller = e.shared().control();
                if verb == "fader" {
                    controller.set_by_name(name, value as f32)
                } else {
                    controller.set_remote(name, value as f32)
                }
                .map_err(|e| e.to_string())?;
            }
            e.shared().touch();
            e.sync_prerecord();
            e.sync_player();
            e.sync_vban();
            Ok(Value::Null)
        }
        "restart" => {
            e.restart_audio();
            Ok(Value::Null)
        }
        "scene" => {
            if let Some(mix) = r.get("mix") {
                e.shared().control().recall_scene(mix).map_err(|err| err.to_string())?;
                e.shared().touch();
                Ok(Value::Null)
            } else {
                let state = e.shared().control().state().clone();
                Ok(json!({"mix":state.scene()}))
            }
        }
        "preset" => {
            let s = slot(r)?;
            let bus = s >= FIRST_BUS;
            let index = if bus { s - FIRST_BUS } else { s };
            let eq = match text(r, "scope")? {
                "eq" => true,
                "channel" => false,
                _ => return Err("Choose eq or channel.".into()),
            };
            let Some(settings) = r.get("settings") else {
                let values = e.shared().control().preset(bus, index, eq);
                return Ok(json!({"settings": values}));
            };
            let values: Option<std::collections::BTreeMap<String, f32>> =
                serde_json::from_value(settings.clone()).map_err(|e| e.to_string())?;
            e.shared().control().apply_preset(bus, index, eq, values.as_ref())?;
            e.shared().touch();
            Ok(Value::Null)
        }
        "label" => {
            let s = slot(r)?;
            e.shared()
                .control()
                .set_label(s >= FIRST_BUS, s % FIRST_BUS, text(r, "text")?);
            e.shared().touch();
            Ok(Value::Null)
        }
        "open" => {
            let s = slot(r)?;
            let choice = match r.get("id") {
                None => return Err("'id' must be a device id, or null for no device.".into()),
                Some(Value::Null) => None,
                Some(_) => {
                    let c = DeviceChoice::from_json(&v)?;
                    if c.asio && c.id.trim_start_matches('{').to_ascii_lowercase().starts_with("87ec120") {
                        return Err("A virtual device follows A1 and cannot be its clock.".into());
                    }
                    if c.asio && s != FIRST_BUS {
                        return Err("Only Bus[0] (A1) can use an ASIO device.".into());
                    }
                    Some(c)
                }
            };
            e.choose(s, choice);
            Ok(Value::Null)
        }
        "save" => {
            let settings: Value = serde_json::from_str(&e.saved().to_json()).expect("our own JSON");
            Ok(json!({ "settings": settings }))
        }
        "load" => {
            let settings = r.get("settings").ok_or("'settings' is missing.")?;
            e.load(Saved::from_json(&settings.to_string())?)?;
            e.sync_prerecord();
            e.sync_player();
            e.sync_vban();
            Ok(Value::Null)
        }
        "record" => {
            match text(r, "action")? {
                "start" => e.start_recording()?,
                "stop" => {
                    e.recorder().stop()?;
                    e.sync_prerecord();
                }
                "pause" => e.recorder().pause(true)?,
                "resume" => e.recorder().pause(false)?,
                a => return Err(format!("There is no action '{a}'. Use start, stop, pause or resume.")),
            }
            Ok(Value::Null)
        }
        "recorder" => {
            let folder = r.get("folder").map(check_folder).transpose()?;
            let prefix = r.get("prefix").map(check_prefix).transpose()?;
            if folder.is_none() && prefix.is_none() {
                return Err("Give 'folder' or 'prefix'.".into());
            }
            if let Some(folder) = folder {
                e.set_recording_folder(folder);
            }
            if let Some(prefix) = prefix {
                e.set_recording_prefix(prefix);
            }
            Ok(Value::Null)
        }
        "player" => {
            let file = r.get("file").map(check_file).transpose()?;
            let action = r
                .get("action")
                .map(|v| {
                    let s = v.as_str().ok_or("'action' must be a text.")?;
                    match s {
                        "play" => Ok(PlayAction::Play),
                        "pause" => Ok(PlayAction::Pause),
                        "resume" => Ok(PlayAction::Resume),
                        "stop" => Ok(PlayAction::Stop),
                        "replay" => Ok(PlayAction::Replay),
                        "rew" => Ok(PlayAction::Rew),
                        "ff" => Ok(PlayAction::Ff),
                        _ => Err(format!(
                            "There is no action '{s}'. Use play, pause, resume, stop, replay, rew or ff."
                        )),
                    }
                })
                .transpose()?;
            let goto = r.get("goto").map(parse_goto).transpose()?;
            if file.is_none() && action.is_none() && goto.is_none() {
                return Err("Give 'file', 'action' or 'goto'.".into());
            }
            if let Some(file) = file {
                e.player().load(file)?;
            }
            if let Some(seconds) = goto {
                e.player().goto(seconds)?;
            }
            if let Some(action) = action {
                e.player().action(action)?;
            }
            Ok(Value::Null)
        }
        "vban-receive" => Ok(json!({"message": e.network().receive_message()})),
        "vban-send" => {
            let index = r
                .get("index")
                .and_then(Value::as_u64)
                .filter(|&i| i < VBAN_STREAMS as u64)
                .ok_or("Choose an output from 0 to 7.")?;
            let channel = r
                .get("channel")
                .map_or(Some(0), Value::as_u64)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or("Choose a channel from 0 to 255.")?;
            e.network()
                .send_message(index as usize, channel, r.get("data").ok_or("Missing data.")?)?;
            Ok(Value::Null)
        }
        "vban" => {
            let outgoing = match text(r, "direction")? {
                "in" => false,
                "out" => true,
                d => return Err(format!("There is no direction '{d}'. Use 'in' or 'out'.")),
            };
            let index = r
                .get("index")
                .and_then(Value::as_u64)
                .filter(|&i| i < VBAN_STREAMS as u64)
                .ok_or("'index' must be between 0 and 7.")? as usize;
            let name = r.get("name").map(check_vban_name).transpose()?;
            let validate = if outgoing {
                crate::config::check_vban_destination
            } else {
                check_vban_ip
            };
            let ip = r.get("ip").map(validate).transpose()?;
            if name.is_none() && ip.is_none() {
                return Err("Give 'name' or 'ip'.".into());
            }
            e.set_vban_endpoint(outgoing, index, name, ip)?;
            Ok(Value::Null)
        }
        "asio" => {
            match text(r, "action")? {
                "panel" => e.asio_control_panel()?,
                a => return Err(format!("There is no action '{a}'. Use panel.")),
            }
            Ok(Value::Null)
        }
        "stop" => {
            e.ask_to_stop();
            Ok(Value::Null)
        }
        _ => unreachable!("checked above"),
    }
}

/// The six filters before bypass, trim and delay. Only the control thread reads the settings.
fn eq_curve(e: &Engine, r: &Map<String, Value>) -> Result<Value, String> {
    use echoline_dsp::eq::{BANDS, Band, FilterType, response_db};
    let index = slot(r)?;
    let channels = match index {
        0..5 => 2,
        FIRST_BUS.. => 8,
        _ => return Err("App inputs use the three tone controls.".into()),
    };
    let channel = r["channel"]
        .as_u64()
        .filter(|&n| n < channels)
        .ok_or("Invalid EQ channel.")?;
    let prefix = format!("{}.EQ.channel[{channel}]", text(r, "slot")?);
    let mut bands = [Band::default(); BANDS];
    {
        let control = e.shared().control();
        for (i, band) in bands.iter_mut().enumerate() {
            let get = |field: &str| {
                control
                    .get_by_name(&format!("{prefix}.cell[{i}].{field}"))
                    .map_err(|err| err.to_string())
            };
            *band = Band {
                on: get("on")? != 0.0,
                kind: FilterType::ALL[get("type")? as usize],
                freq: get("f")?,
                gain_db: get("gain")?,
                q: get("q")?,
            };
        }
    }
    let rate = e.shared().rate.load(std::sync::atomic::Ordering::Relaxed) as f32;
    let curve: Vec<_> = (0..=300)
        .map(|i| response_db(&bands, 20.0 * 10.0f32.powf(i as f32 / 100.0), rate))
        .collect();
    Ok(json!({ "db": curve }))
}

#[cfg(windows)]
fn devices() -> Result<Value, String> {
    use echoline_io::asio::win::list as list_asio;
    use echoline_io::wasapi::{Direction, com, list};
    let r = com()
        .and_then(|_com| list())
        .map_err(|e| format!("Windows cannot list the devices: {}", e.message()))?;
    let all: Vec<Value> = r
        .into_iter()
        .map(|d| json!({ "id": d.id, "name": d.name, "input": d.direction == Direction::Input, "default": d.default }))
        .collect();
    let asio: Vec<Value> = list_asio()
        .into_iter()
        .filter(|d| {
            !d.clsid
                .trim_start_matches('{')
                .to_ascii_lowercase()
                .starts_with("87ec120")
        })
        .map(|d| json!({ "id": d.clsid, "name": d.name }))
        .collect();
    Ok(json!({ "devices": all, "asio": asio }))
}

#[cfg(not(windows))]
fn devices() -> Result<Value, String> {
    Ok(json!({ "devices": [], "asio": [] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_and_asio_commands_validate_inputs() {
        let dir = std::env::temp_dir().join(format!("echoline-req-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (e, _) = Engine::start(&dir).unwrap();

        let bad_slot = answer(&e, r#"{"verb":"open","slot":"Strip[0]","id":"{x}","asio":true}"#);
        assert!(bad_slot.contains("\"ok\":false"), "{bad_slot}");

        let panel = answer(&e, r#"{"verb":"asio","action":"panel"}"#);
        assert!(panel.contains("\"ok\":false"), "{panel}");

        let devs = answer(&e, r#"{"verb":"devices"}"#);
        assert!(devs.contains("\"asio\":"), "{devs}");

        let ok = answer(
            &e,
            r#"{"verb":"open","slot":"Bus[0]","id":"{x}","asio":true,"rate":96000,"frames":128}"#,
        );
        assert!(ok.contains("\"ok\":true"), "{ok}");
        let bus0 = e.saved().devices[FIRST_BUS].clone().unwrap();
        assert!(bus0.asio);
        assert_eq!((bus0.rate, bus0.frames), (Some(96000), Some(128)));

        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
