//! Playing audio files through commands, on the internal clock.

use echoline_dsp::{CHANNELS, Frame};
use echoline_engine::core::Engine;
use echoline_engine::requests::answer;
use echoline_record::{Container, Depth, Production, Reader, Spec, Writer};
use echoline_testkit::{channel, on_channels, sine, tone};
use serde_json::{Value, json};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("echoline-player-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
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
fn player(e: &Engine) -> Value {
    ok(e, json!({"verb": "status"}))["player"].clone()
}
fn write_sine(path: &Path, container: Container, rate: u32, seconds: f64) {
    let frames = (f64::from(rate) * seconds) as usize;
    let x = on_channels(&sine(1000.0, 0.25, f64::from(rate), frames), &[0, 1]);
    let spec = Spec {
        container,
        depth: Depth::Float32,
        channels: 2,
        rate,
        production: Production::default(),
    };
    let mut w = Writer::new(File::create(path).unwrap(), spec).unwrap();
    w.write(&x).unwrap();
    w.finish().unwrap();
}

#[test]
fn plays_aiff_and_wav_into_buses_and_supports_transport_controls() {
    let dir = Folder::new("basic");
    let aiff = dir.file("tone.aiff");
    write_sine(&aiff, Container::Aiff, 44100, 1.0);

    let (e, _) = Engine::start(&dir.0).unwrap();
    assert_eq!(player(&e)["state"], "empty");
    assert_eq!(ask(&e, json!({"verb": "player"}))["ok"], false);
    assert_eq!(ask(&e, json!({"verb": "player", "action": "play"}))["ok"], false);
    assert_eq!(ask(&e, json!({"verb": "player", "file": "relative.wav"}))["ok"], false);

    // Load an AIFF at 44.1 kHz and route player to A1 while recording A1.
    ok(&e, json!({"verb": "player", "file": aiff}));
    assert_eq!(player(&e)["state"], "stopped");
    assert_eq!(player(&e)["duration"], 1.0);

    let takes = dir.file("takes");
    ok(&e, json!({"verb": "recorder", "folder": takes}));
    set(&e, "Recorder.ArmBus[0]", 1.0);
    set(&e, "Recorder.gain", -6.0);
    ok(&e, json!({"verb": "record", "action": "start"}));
    ok(&e, json!({"verb": "player", "action": "play"}));
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(player(&e)["state"], "playing");
    assert!(player(&e)["position"].as_f64().unwrap() > 0.1);

    ok(&e, json!({"verb": "player", "action": "pause"}));
    let paused_pos = player(&e)["position"].as_f64().unwrap();
    assert_eq!(player(&e)["state"], "paused");
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(player(&e)["position"].as_f64().unwrap(), paused_pos);

    ok(&e, json!({"verb": "player", "action": "resume"}));
    std::thread::sleep(Duration::from_millis(200));
    ok(&e, json!({"verb": "record", "action": "stop"}));
    ok(&e, json!({"verb": "player", "action": "stop"}));
    assert_eq!(player(&e)["state"], "stopped");
    assert_eq!(player(&e)["position"], 0.0);

    // Recorded A1 contains the 1 kHz tone at ~ -18 dBFS (0.25 at -6 dB), resampled cleanly.
    let rec_files = ok(&e, json!({"verb": "status"}))["recorder"]["files"].clone();
    let wav = PathBuf::from(rec_files[0].as_str().unwrap());
    let mut r = Reader::open(BufReader::new(File::open(wav).unwrap())).unwrap();
    let mut frames: Vec<Frame> = vec![[0.0; CHANNELS]; r.frames() as usize];
    let n = r.read(&mut frames).unwrap();
    let peak_tone = tone(&channel(&frames[..n], 0), 1000.0, 48000.0);
    assert!(peak_tone > 0.05, "expected audible 1 kHz tone, got {peak_tone}");

    // Seek, ff, rew, replay, unload.
    ok(&e, json!({"verb": "player", "goto": "00:00:00.5"}));
    assert_eq!(player(&e)["position"], 0.5);
    ok(&e, json!({"verb": "player", "action": "ff"}));
    assert_eq!(player(&e)["position"], 1.0);
    ok(&e, json!({"verb": "player", "action": "rew"}));
    assert_eq!(player(&e)["position"], 0.0);
    ok(&e, json!({"verb": "player", "file": null}));
    assert_eq!(player(&e)["state"], "empty");
}

#[test]
fn play_on_load_and_loop_keep_playing_past_file_end() {
    let dir = Folder::new("loop");
    let wav = dir.file("short.wav");
    write_sine(&wav, Container::Wav, 48000, 0.25);

    let (e, _) = Engine::start(&dir.0).unwrap();
    set(&e, "Recorder.mode.PlayOnLoad", 1.0);
    set(&e, "Recorder.mode.Loop", 1.0);
    ok(&e, json!({"verb": "player", "file": wav}));
    assert_eq!(player(&e)["state"], "playing");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(player(&e)["state"], "playing");

    // Pausing after the first wrap must keep the playhead within the loop.
    ok(&e, json!({"verb": "player", "action": "pause"}));
    let paused = player(&e);
    assert_eq!(paused["state"], "paused");
    assert!(paused["position"].as_f64().unwrap() < 0.25, "{paused}");
    ok(&e, json!({"verb": "player", "action": "resume"}));

    // Turning loop off lets the playback end and return to stopped.
    set(&e, "Recorder.mode.Loop", 0.0);
    let end = Instant::now() + Duration::from_secs(3);
    while player(&e)["state"] == "playing" {
        assert!(Instant::now() < end, "{}", player(&e));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(player(&e)["state"], "stopped");
}

#[cfg(windows)]
#[test]
fn plays_mp3_recorded_by_media_foundation() {
    let dir = Folder::new("mp3");
    let mp3 = dir.file("sample.mp3");
    std::fs::write(&mp3, []).unwrap();
    {
        let mut w = echoline_engine::mp3::Mp3Writer::new(&mp3, 48000, 2, 192).unwrap();
        let x = on_channels(&sine(1000.0, 0.25, 48000.0, 24000), &[0, 1]);
        w.write(&x).unwrap();
        w.finish().unwrap();
    }

    let (e, _) = Engine::start(&dir.0).unwrap();
    set(&e, "Recorder.mode.PlayOnLoad", 1.0);
    ok(&e, json!({"verb": "player", "file": mp3}));
    assert_eq!(player(&e)["state"], "playing");
    assert!(player(&e)["duration"].as_f64().unwrap() >= 0.4);
    let end = Instant::now() + Duration::from_secs(3);
    while player(&e)["state"] == "playing" {
        assert!(Instant::now() < end, "{}", player(&e));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(player(&e)["state"], "stopped");
}
