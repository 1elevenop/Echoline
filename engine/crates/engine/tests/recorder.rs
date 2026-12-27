//! Recording through commands, on the internal clock.

use echoline_engine::core::Engine;
use echoline_engine::requests::answer;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("echoline-recorder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        Self(p)
    }
    fn takes(&self) -> PathBuf {
        self.0.join("takes")
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ask(e: &Engine, request: Value) -> Value {
    serde_json::from_str(&answer(e, &request.to_string())).unwrap()
}
fn ok(e: &Engine, request: Value) -> Value {
    let a = ask(e, request);
    assert_eq!(a["ok"], true, "{a}");
    a
}
fn set(e: &Engine, name: &str, value: f64) {
    ok(e, json!({"verb": "set", "name": name, "value": value}));
}
fn record(e: &Engine, action: &str) -> Value {
    ask(e, json!({"verb": "record", "action": action}))
}
fn status(e: &Engine) -> Value {
    ok(e, json!({"verb": "status"}))["recorder"].clone()
}
fn engine(dir: &Folder) -> Engine {
    let (e, _) = Engine::start(&dir.0).unwrap();
    ok(&e, json!({"verb": "recorder", "folder": dir.takes()}));
    e
}
fn wait_for(e: &Engine, seconds: f64) {
    let end = Instant::now() + Duration::from_secs(20);
    while status(e)["seconds"].as_f64().unwrap() < seconds {
        assert!(Instant::now() < end, "{}", status(e));
        std::thread::sleep(Duration::from_millis(20));
    }
}
/// Frames of a 24-bit stereo WAV file, from its header; the header must match the file.
fn frames(path: &Path) -> usize {
    let b = std::fs::read(path).unwrap();
    let at = b.windows(4).position(|w| w == b"data").unwrap();
    let len = u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
    assert_eq!(b.len(), at + 8 + len, "{}", path.display());
    len / 6
}
fn files(v: &Value) -> Vec<PathBuf> {
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap().into())
        .collect()
}

#[test]
fn records_pauses_and_stops() {
    let dir = Folder::new("basic");
    let e = engine(&dir);
    assert_eq!(status(&e)["state"], "stopped");
    assert!(record(&e, "start")["error"].as_str().unwrap().contains("armed"));
    assert!(record(&e, "pause")["error"].as_str().unwrap().contains("No recording"));
    assert_eq!(record(&e, "stop")["ok"], true, "stopping twice is not a mistake");
    assert!(!dir.takes().exists());

    set(&e, "Recorder.ArmStrip[0]", 1.0);
    set(&e, "Recorder.ArmStrip[5]", 1.0);
    set(&e, "Recorder.ArmBus[0]", 1.0);
    ok(&e, json!({"verb": "label", "slot": "Strip[0]", "text": "Mic: 1/2"}));
    assert_eq!(record(&e, "start")["ok"], true);
    assert!(record(&e, "start")["error"].as_str().unwrap().contains("already"));
    wait_for(&e, 0.3);
    assert_eq!(status(&e)["state"], "recording");

    assert_eq!(record(&e, "pause")["ok"], true);
    std::thread::sleep(Duration::from_millis(150));
    let paused = status(&e);
    assert_eq!(paused["state"], "paused");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(status(&e)["seconds"], paused["seconds"]);
    assert_eq!(record(&e, "resume")["ok"], true);
    wait_for(&e, paused["seconds"].as_f64().unwrap() + 0.2);

    assert_eq!(record(&e, "stop")["ok"], true);
    let s = status(&e);
    assert_eq!(
        (&s["state"], &s["lost"], &s["problem"]),
        (&json!("stopped"), &json!(0), &Value::Null)
    );
    let f = files(&s);
    let ends = ["Mic_ 1_2.wav", "Apps 1.wav", "A1.wav"];
    assert_eq!(f.len(), 3);
    for (f, end) in f.iter().zip(ends) {
        assert!(f.to_str().unwrap().ends_with(end), "{}", f.display());
    }
    assert!(frames(&f[0]) > 20_000);
    assert!(
        f.iter().all(|x| frames(x) == frames(&f[0])),
        "all tracks are equally long"
    );

    // The next recording gets new files.
    assert_eq!(record(&e, "start")["ok"], true);
    assert!(files(&status(&e)).iter().all(|x| !f.contains(x)));
    assert_eq!(record(&e, "stop")["ok"], true);
}

#[test]
fn closing_the_engine_completes_the_files() {
    for by_command in [false, true] {
        let dir = Folder::new(if by_command { "command" } else { "drop" });
        let e = engine(&dir);
        set(&e, "Recorder.ArmBus[7]", 1.0);
        assert_eq!(record(&e, "start")["ok"], true);
        wait_for(&e, 0.2);
        let f = files(&status(&e));
        if by_command {
            ok(&e, json!({"verb": "stop"}));
        }
        let begin = Instant::now();
        drop(e);
        assert!(begin.elapsed() < Duration::from_millis(1900));
        assert!(frames(&f[0]) >= 9_600);
    }
}

#[test]
fn the_folder_is_checked_and_saved() {
    let dir = Folder::new("folder");
    let e = engine(&dir);
    for bad in [json!("takes"), json!(""), json!(5), json!("C:\\a\u{1}b")] {
        assert_eq!(
            ask(&e, json!({"verb": "recorder", "folder": bad}))["ok"],
            false,
            "{bad}"
        );
    }
    assert_eq!(ask(&e, json!({"verb": "recorder"}))["ok"], false);
    assert_eq!(record(&e, "dance")["ok"], false);
    assert_eq!(status(&e)["folder"], json!(dir.takes()));
    drop(e);
    let (e, warning) = Engine::start(&dir.0).unwrap();
    assert_eq!(warning, None);
    assert_eq!(status(&e)["folder"], json!(dir.takes()));

    // A folder that cannot be created: a file is in the way.
    std::fs::write(dir.takes(), "x").unwrap();
    set(&e, "Recorder.ArmBus[0]", 1.0);
    let a = record(&e, "start");
    assert!(a["error"].as_str().unwrap().contains("Cannot create"), "{a}");
    assert_eq!(status(&e)["state"], "stopped");
    set(&e, "Recorder.bitResolution", 17.0);
    assert!(record(&e, "start")["error"].as_str().unwrap().contains("17 bits"));

    ok(&e, json!({"verb": "recorder", "folder": null}));
    assert!(status(&e)["folder"].as_str().unwrap().ends_with("Echoline"));
}
