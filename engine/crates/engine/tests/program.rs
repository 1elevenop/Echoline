//! The real program on Windows: pipe, single copy, levels page, and (opt-in) a sound device.
#![cfg(windows)]

use echoline_engine::levels::SIZE;
use echoline_engine::pipe::{ask, levels_name, pipe_name};
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_echoline-engine");

struct Program {
    child: Child,
    name: String,
    folder: PathBuf,
}

impl Program {
    fn start(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("echoline-program-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut p = Self {
            child: Self::launch(name, &folder),
            name: name.into(),
            folder,
        };
        p.wait_until_ready();
        p
    }

    fn launch(name: &str, folder: &PathBuf) -> Child {
        Command::new(EXE)
            .args(["--name", name, "--data"])
            .arg(folder)
            .spawn()
            .unwrap()
    }

    fn wait_until_ready(&mut self) {
        let end = Instant::now() + Duration::from_secs(20);
        while ask(&self.pipe(), r#"{"verb":"version"}"#).is_err() {
            assert!(Instant::now() < end, "the engine does not answer");
            assert!(self.child.try_wait().unwrap().is_none(), "the engine ended");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn pipe(&self) -> String {
        pipe_name(&format!("-{}", self.name))
    }

    fn ask(&self, r: Value) -> Value {
        serde_json::from_str(&ask(&self.pipe(), &r.to_string()).unwrap()).unwrap()
    }

    fn stop(&mut self) {
        assert_eq!(self.ask(json!({"verb": "stop"}))["ok"], true);
        let end = Instant::now() + Duration::from_secs(10);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "the engine does not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn commands_restart_and_a_second_copy() {
    let mut p = Program::start("commands");
    let out = Command::new(EXE)
        .args([
            "--name",
            "commands",
            "--ask",
            r#"{"verb":"set","name":"Strip[0].Gain","value":-3}"#,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), r#"{"ok":true}"#);
    let second = Command::new(EXE)
        .args(["--name", "commands"])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(second.code(), Some(2));
    assert!(p.ask(json!({"verb": "devices"}))["devices"].is_array());
    let cell = "Bus[7].EQ.channel[7].cell[5]";
    for (field, value) in [("f", 200.0), ("gain", 6.0), ("on", 1.0)] {
        p.ask(json!({"verb": "set", "name": format!("{cell}.{field}"), "value": value}));
    }
    let curve = p.ask(json!({"verb": "eq", "slot": "Bus[7]", "channel": 7}));
    assert_eq!(curve["db"].as_array().unwrap().len(), 301);
    assert!((curve["db"][100].as_f64().unwrap() - 6.0).abs() < 0.01);
    let flat = p.ask(json!({"verb": "eq", "slot": "Strip[0]", "channel": 1}));
    assert_eq!(flat["db"][100], 0.0);
    // A device that does not exist must not disturb anything.
    p.ask(json!({"verb": "open", "slot": "Strip[0]", "id": "no such device"}));
    p.ask(json!({"verb": "open", "slot": "Bus[0]", "id": "no such device"}));
    std::thread::sleep(Duration::from_millis(1500));
    let s = p.ask(json!({"verb": "status"}));
    assert_eq!(s["clock"], "internal");
    assert!(s["devices"][0]["state"].as_str().unwrap().starts_with("waiting"), "{s}");
    assert!(s["frames"].as_u64().unwrap() > 24_000, "{s}");
    p.stop();

    p.child = Program::launch("commands", &p.folder);
    p.wait_until_ready();
    assert_eq!(p.ask(json!({"verb": "get", "name": "Strip[0].Gain"}))["value"], -3.0);
    let preset = p.ask(json!({"verb":"preset","slot":"Strip[0]","scope":"channel"}));
    assert_eq!(preset["settings"]["Gain"], -3.0);
    p.ask(json!({"verb":"preset","slot":"Strip[1]","scope":"channel","settings":preset["settings"]}));
    assert_eq!(p.ask(json!({"verb":"get","name":"Strip[1].Gain"}))["value"], -3.0);
    p.ask(json!({"verb":"preset","slot":"Strip[1]","scope":"channel","settings":null}));
    assert_eq!(p.ask(json!({"verb":"get","name":"Strip[1].Gain"}))["value"], 0.0);
    let scene = p.ask(json!({"verb":"scene"}));
    p.ask(json!({"verb":"set","name":"Option.RemoteGainLimit","value":1}));
    assert_eq!(p.ask(json!({"verb":"set","name":"Bus[2].Gain","value":4}))["ok"], false);
    p.ask(json!({"verb":"fader","name":"Strip[0].Gain","value":2}));
    p.ask(json!({"verb":"set","name":"Bus[2].Gain","value":0}));
    p.ask(json!({"verb":"set","name":"Strip[0].Gain","value":-12}));
    p.ask(json!({"verb":"set","name":"Recorder.kbps","value":256}));
    p.ask(json!({"verb":"scene","mix":scene["mix"]}));
    assert_eq!(p.ask(json!({"verb":"get","name":"Strip[0].Gain"}))["value"], -3.0);
    assert_eq!(p.ask(json!({"verb":"get","name":"Recorder.kbps"}))["value"], 256.0);
    p.stop();
}

#[test]
fn bad_clients_do_not_stop_the_engine() {
    let p = Program::start("clients");
    let open = || OpenOptions::new().read(true).write(true).open(p.pipe()).unwrap();
    // Hangs up in the middle of a request, several times.
    for _ in 0..20 {
        open().write_all(b"{\"verb\":").unwrap();
        // The connection needs a moment to come back.
        std::thread::sleep(Duration::from_millis(20));
    }
    // Sends far too much without a line end.
    let mut f = open();
    let _ = f.write_all(&vec![b'x'; 70 * 1024]);
    let mut answer = String::new();
    let _ = f.read_to_string(&mut answer);
    assert!(answer.contains("too long"), "{answer}");
    drop(f);
    // Several requests at once on one connection.
    let mut f = open();
    f.write_all(b"{\"verb\":\"version\"}\n{\"verb\":\"x\"}\n{\"verb\":\"version\"}\n")
        .unwrap();
    let mut lines = 0;
    let mut b = [0u8; 1];
    while lines < 3 {
        f.read_exact(&mut b).unwrap();
        lines += usize::from(b[0] == b'\n');
    }
    // One silent client must not block the others.
    let _silent = open();
    assert_eq!(p.ask(json!({"verb": "version"}))["ok"], true);

    // A client that never stops asking must not keep the engine from ending.
    let mut p = p;
    let mut busy = OpenOptions::new().read(true).write(true).open(p.pipe()).unwrap();
    let asker = std::thread::spawn(move || {
        let mut b = [0u8; 4096];
        while busy.write_all(b"{\"verb\":\"version\"}\n").is_ok() && busy.read(&mut b).is_ok_and(|n| n > 0) {}
    });
    p.stop();
    asker.join().unwrap();
}

#[test]
fn the_levels_page_is_readable_and_read_only() {
    use windows::Win32::System::Memory::*;
    use windows::core::HSTRING;
    let p = Program::start("levels");
    let name = HSTRING::from(levels_name("-levels"));
    // SAFETY: the view is SIZE bytes long and used only while it is mapped.
    unsafe {
        assert!(
            OpenFileMappingW(FILE_MAP_WRITE.0, false, &name).is_err(),
            "other programs can write"
        );
        let h = OpenFileMappingW(FILE_MAP_READ.0, false, &name).unwrap();
        let v = MapViewOfFile(h, FILE_MAP_READ, 0, 0, SIZE);
        assert!(!v.Value.is_null());
        let word = |i: usize| std::ptr::read_volatile(v.Value.cast::<u32>().add(i));
        assert_eq!(word(0), u32::from_le_bytes(*b"ELVL"));
        let first = (word(3), word(6));
        std::thread::sleep(Duration::from_millis(500));
        assert!(word(3) > first.0 && word(6) > first.1);
        assert_eq!(word(4), 48000);
        UnmapViewOfFile(v).unwrap();
        windows::Win32::Foundation::CloseHandle(h).unwrap();
    }
    drop(p);
}

/// Use a shared playback device for the clock. Keep the test tone on an unconnected bus.
#[test]
fn record_and_play_with_a_device_clock() {
    if std::env::var_os("ECHOLINE_RECORDER_DEVICE_TEST").is_none() {
        return;
    }
    use echoline_record::{Container, Depth, Production, Reader, Spec, Writer};
    use echoline_testkit::{channel, on_channels, sine, tone};
    use std::fs::File;

    let p = Program::start("recdevice");
    let ok = |request: Value| {
        let reply = p.ask(request);
        assert_eq!(reply["ok"], true, "{reply}");
        reply
    };
    let list = ok(json!({"verb": "devices"}));
    let device = list["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["input"] == false && d["default"] == true)
        .expect("no default playback device");
    ok(json!({"verb": "open", "slot": "Bus[0]", "id": device["id"], "exclusive": false}));
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let status = ok(json!({"verb": "status"}));
        if status["clock"] == "device" {
            break;
        }
        assert!(Instant::now() < end, "{}", status["devices"]);
        std::thread::sleep(Duration::from_millis(100));
    }

    std::fs::create_dir_all(&p.folder).unwrap();
    let path = p.folder.join("source.wav");
    let spec = Spec {
        container: Container::Wav,
        depth: Depth::Float32,
        channels: 2,
        rate: 48000,
        production: Production::default(),
    };
    let mut writer = Writer::new(File::create(&path).unwrap(), spec).unwrap();
    writer
        .write(&on_channels(&sine(1000.0, 0.25, 48000.0, 48000), &[0, 1]))
        .unwrap();
    writer.finish().unwrap();
    for (name, value) in [("Recorder.A1", 0), ("Recorder.A2", 1), ("Recorder.ArmBus[1]", 1)] {
        ok(json!({"verb": "set", "name": name, "value": value}));
    }
    ok(json!({"verb": "recorder", "folder": p.folder}));
    ok(json!({"verb": "player", "file": path}));
    ok(json!({"verb": "record", "action": "start"}));
    ok(json!({"verb": "player", "action": "play"}));
    std::thread::sleep(Duration::from_millis(750));
    let status = ok(json!({"verb": "status"}));
    assert_eq!(status["clock"], "device");
    assert_eq!(status["player"]["state"], "playing");
    ok(json!({"verb": "record", "action": "stop"}));
    let rec = ok(json!({"verb": "status"}))["recorder"].clone();
    assert_eq!(rec["lost"], 0, "{rec}");
    assert_eq!(rec["problem"], Value::Null, "{rec}");
    let file = File::open(rec["files"][0].as_str().unwrap()).unwrap();
    let mut reader = Reader::open(file).unwrap();
    let mut frames = vec![[0.0; 8]; reader.frames() as usize];
    let n = reader.read(&mut frames).unwrap();
    assert!(tone(&channel(&frames[..n], 0), 1000.0, f64::from(reader.rate())) > 0.1);
}

/// Needs a playback device: `ECHOLINE_SOUND_TEST=1 cargo test -p echoline-engine sound -- --nocapture`
#[test]
fn sound_device_runs_the_mix() {
    if std::env::var_os("ECHOLINE_SOUND_TEST").is_none() {
        return;
    }
    let p = Program::start("sound");
    let list = p.ask(json!({"verb": "devices"}));
    println!("{list}");
    let device = list["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["input"] == false && d["default"] == true);
    let id = device.expect("no default playback device")["id"].clone();
    for exclusive in [false, true] {
        p.ask(json!({"verb": "open", "slot": "Bus[0]", "id": id, "exclusive": exclusive}));
        std::thread::sleep(Duration::from_secs(2));
        let a = p.ask(json!({"verb": "status"}));
        let t = Instant::now();
        std::thread::sleep(Duration::from_secs(5));
        let b = p.ask(json!({"verb": "status"}));
        println!("exclusive {exclusive}: {b}");
        assert_eq!(
            (&b["clock"], &b["devices"][0]["state"]),
            (&json!("device"), &json!("running"))
        );
        let frames = (b["frames"].as_u64().unwrap() - a["frames"].as_u64().unwrap()) as f64;
        let rate = frames / t.elapsed().as_secs_f64();
        let want = b["rate"].as_f64().unwrap();
        assert!(
            (rate / want - 1.0).abs() < 0.03,
            "{rate} frames per second, expected {want}"
        );
    }
    // Without the device the internal clock takes over.
    p.ask(json!({"verb": "open", "slot": "Bus[0]", "id": null}));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(p.ask(json!({"verb": "status"}))["clock"], "internal");
}
