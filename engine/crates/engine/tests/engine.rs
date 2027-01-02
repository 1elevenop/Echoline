//! The engine without devices: commands, the internal clock and the settings file.

use echoline_engine::core::Engine;
use echoline_engine::requests::{MAX_LINE, answer};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("echoline-engine-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        Self(p)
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

#[test]
fn settings_survive_a_restart_and_the_clock_runs() {
    let dir = Folder::new("restart");
    let (e, warning) = Engine::start(&dir.0).unwrap();
    assert_eq!(warning, None);
    assert_eq!(ask(&e, json!({"verb": "version"}))["protocol"], 1);
    assert_eq!(
        ask(&e, json!({"verb": "set", "name": "Strip[0].Gain", "value": -7.5})),
        json!({"ok": true})
    );
    assert_eq!(
        ask(&e, json!({"verb": "set", "name": "Bus[1].mode.Amix", "value": 1}))["ok"],
        true
    );
    assert_eq!(
        ask(&e, json!({"verb": "label", "slot": "Strip[0]", "text": "Mic"}))["ok"],
        true
    );
    assert_eq!(
        ask(&e, json!({"verb": "open", "slot": "Bus[1]", "id": "x", "periodMs": 3}))["ok"],
        true
    );
    let before = ask(&e, json!({"verb": "status"}));
    std::thread::sleep(Duration::from_millis(500));
    let after = ask(&e, json!({"verb": "status"}));
    let frames = after["frames"].as_u64().unwrap() - before["frames"].as_u64().unwrap();
    // Half a second is 24000 frames. Test machines can be slow, but the clock must catch up.
    assert!((14_000..40_000).contains(&frames), "{frames} frames in 0.5 s");
    assert_eq!((&after["clock"], &after["rate"]), (&json!("internal"), &json!(48000)));
    assert_eq!(after["devices"][0]["slot"], "Bus[1]");
    assert_eq!(after["devices"][0]["periodMs"], 3.0);
    assert_eq!(
        (&after["labels"], &after["changes"]),
        (&json!({"Strip[0]": "Mic"}), &json!(4))
    );
    let many = json!({"verb": "get", "names": ["Strip[0].Gain", "Bus[1].mode", "Strip[7].A1"]});
    assert_eq!(ask(&e, many), json!({"values": [-7.5, 1.0, 1.0], "ok": true}));
    drop(e);

    let (e, warning) = Engine::start(&dir.0).unwrap();
    assert_eq!(warning, None);
    assert_eq!(ask(&e, json!({"verb": "get", "name": "strip[0].gain"}))["value"], -7.5);
    assert_eq!(ask(&e, json!({"verb": "get", "name": "Bus[1].mode"}))["value"], 1.0);
    let saved = ask(&e, json!({"verb": "save"}))["settings"].clone();
    assert_eq!(saved["mixer"]["labels"]["Strip[0]"], "Mic");
    assert_eq!(saved["devices"]["Bus[1]"]["periodMs"], 3.0);

    // The same settings load into another engine.
    let other = Folder::new("other");
    let (e2, _) = Engine::start(&other.0).unwrap();
    assert_eq!(ask(&e2, json!({"verb": "load", "settings": saved}))["ok"], true);
    assert_eq!(e2.saved(), e.saved());
}

#[test]
fn wrong_requests_get_an_error_and_change_nothing() {
    let dir = Folder::new("wrong");
    let (e, _) = Engine::start(&dir.0).unwrap();
    let before = e.saved();
    for (request, part) in [
        ("", "JSON"),
        ("{", "JSON"),
        ("[]", "object"),
        ("{}", "verb"),
        (r#"{"verb":"format c:"}"#, "no command"),
        (r#"{"verb":"status","x":1}"#, "no field 'x'"),
        (r#"{"verb":"set","name":"Strip[0].Gain"}"#, "number"),
        (r#"{"verb":"set","name":"Strip[0].Gain","value":99}"#, "not between"),
        (r#"{"verb":"set","name":"Strip[0].Gain","value":1e300}"#, "not between"),
        (r#"{"verb":"set","name":"Nothing","value":1}"#, "no parameter"),
        (r#"{"verb":"open","slot":"Strip[9]","id":null}"#, "Strip[9]"),
        (r#"{"verb":"open","slot":"Strip[0]"}"#, "id"),
        (r#"{"verb":"open","slot":"Strip[0]","id":"a","periodMs":0}"#, "periodMs"),
        (r#"{"verb":"get","names":["Strip[0].Gain","x"]}"#, "no parameter"),
        (r#"{"verb":"get","names":[1]}"#, "texts"),
        (r#"{"verb":"load","settings":{}}"#, "not an Echoline"),
        (
            r#"{"verb":"load","settings":{"kind":"echoline-engine","version":1,"mixer":{"kind":"echoline-mixer","version":9}}}"#,
            "newer",
        ),
    ] {
        let a: Value = serde_json::from_str(&answer(&e, request)).unwrap();
        assert_eq!(a["ok"], false, "{request}");
        assert!(a["error"].as_str().unwrap().contains(part), "{request}: {a}");
    }
    assert!(answer(&e, &" ".repeat(MAX_LINE + 1)).contains("too long"));
    // Very deep JSON must not overflow the stack.
    assert!(answer(&e, &"[".repeat(MAX_LINE)).contains("\"ok\":false"));
    assert_eq!(e.saved(), before);
    assert_eq!(ask(&e, json!({"verb": "version"}))["ok"], true);
}

#[test]
fn stop_ends_the_housekeeping() {
    let dir = Folder::new("stop");
    let (e, _) = Engine::start(&dir.0).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| e.housekeeping(|_| {}));
        assert_eq!(ask(&e, json!({"verb": "stop"}))["ok"], true);
    });
}
