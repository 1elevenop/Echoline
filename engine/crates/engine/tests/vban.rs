//! End-to-end VBAN network audio tests (UDP loopback, quality levels, rates, error lights).

use echoline_dsp::Frame;
use echoline_engine::core::Engine;
use echoline_engine::requests::answer;
use echoline_record::{Container, Depth, Production, Reader, Spec, Writer};
use echoline_testkit::{channel, on_channels, residual, sine, tone};
use echoline_vban::audio::encode_pcm_packet;
use echoline_vban::{DataType, MAX_PACKET_SIZE, StreamName};
use serde_json::{Value, json};
use std::fs::File;
use std::io::BufReader;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("echoline-vban-{name}-{}", std::process::id()));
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

fn free_udp_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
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

fn write_sine(path: &Path, rate: u32, seconds: f64) {
    let frames = (f64::from(rate) * seconds) as usize;
    let x = on_channels(&sine(1000.0, 0.25, f64::from(rate), frames), &[0, 1]);
    let spec = Spec {
        container: Container::Wav,
        depth: Depth::Float32,
        channels: 2,
        rate,
        production: Production::default(),
    };
    let mut w = Writer::new(File::create(path).unwrap(), spec).unwrap();
    w.write(&x).unwrap();
    w.finish().unwrap();
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < timeout, "timed out after {timeout:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn messages_require_an_explicit_sender_and_never_execute_text() {
    let dir = Folder::new("messages");
    let (e, _) = Engine::start(&dir.0).unwrap();
    let port = free_udp_port();
    let send = json!({"verb":"vban-send","index":0,"channel":3,"data":"Strip[0].Gain=-30;"});
    assert_eq!(ask(&e, send.clone())["ok"], false);
    ok(
        &e,
        json!({"verb":"vban","direction":"out","index":0,"name":"Events","ip":"localhost"}),
    );
    ok(
        &e,
        json!({"verb":"vban","direction":"in","index":0,"name":"Events","ip":""}),
    );
    set(&e, "vban.instream[0].port", f64::from(port));
    set(&e, "vban.outstream[0].port", f64::from(port));
    set(&e, "vban.instream[0].on", 1.0);
    set(&e, "vban.outstream[0].on", 1.0);
    set(&e, "vban.Enable", 1.0);
    std::thread::sleep(Duration::from_millis(100));
    ok(&e, send.clone());
    std::thread::sleep(Duration::from_millis(50));
    assert!(ok(&e, json!({"verb":"vban-receive"}))["message"].is_null());
    ok(&e, json!({"verb":"vban","direction":"in","index":0,"ip":"127.0.0.1"}));
    std::thread::sleep(Duration::from_millis(50));
    for request in [
        send,
        json!({"verb":"vban-send","index":0,"channel":3,"data":[144,60,100]}),
    ] {
        ok(&e, request.clone());
        wait_until(Duration::from_secs(2), || {
            let event = ok(&e, json!({"verb":"vban-receive"}));
            event["message"]["data"] == request["data"] && event["message"]["channel"] == 3
        });
    }
    assert_eq!(ok(&e, json!({"verb":"get","name":"Strip[0].Gain"}))["value"], 0.0);
    set(&e, "vban.Enable", 0.0);
}

#[test]
fn disabled_by_default_and_binds_no_socket() {
    let dir = Folder::new("default-off");
    let (e, _) = Engine::start(&dir.0).unwrap();
    assert_eq!(ask(&e, json!({"verb": "get", "name": "vban.Enable"}))["value"], 0.0);

    let port = free_udp_port();
    set(&e, "vban.instream[0].port", f64::from(port));
    ok(
        &e,
        json!({"verb": "vban", "direction": "in", "index": 0, "name": "OffTest", "ip": "127.0.0.1"}),
    );
    set(&e, "vban.instream[0].on", 1.0);
    std::thread::sleep(Duration::from_millis(40));

    // Because vban.Enable is off, no socket is bound on `port`.
    let sock = UdpSocket::bind(("0.0.0.0", port)).expect("port must remain unbound while vban.Enable is off");
    drop(sock);

    let vban = ok(&e, json!({"verb": "status"}))["vban"].clone();
    assert_eq!(vban["enabled"], false);
    assert_eq!(vban["instreams"][0]["state"], "off");
    assert_eq!(vban["instreams"][0]["error"], false);
}

#[test]
fn loopback_audio_over_udp_between_outstream_and_instream() {
    let dir = Folder::new("loopback");
    let wav = dir.file("tone.wav");
    let rec_dir = dir.file("rec");
    std::fs::create_dir_all(&rec_dir).unwrap();
    write_sine(&wav, 48_000, 1.5);

    let port = free_udp_port();
    let (e, _) = Engine::start(&dir.0).unwrap();

    // Player -> Bus[1] (A2) -> VBAN Out[0] -> UDP -> VBAN In[0] -> Strip[2] -> Bus[2] (A3) -> Recorder.
    set(&e, "Recorder.A1", 0.0);
    set(&e, "Recorder.A2", 1.0);
    set(&e, "Recorder.mode.Loop", 1.0);
    set(&e, "Strip[2].A1", 0.0);
    set(&e, "Strip[2].A3", 1.0);
    set(&e, "Recorder.ArmBus[2]", 1.0);
    set(&e, "Recorder.bitResolution", 24.0);
    set(&e, "Recorder.Channel", 2.0);
    ok(&e, json!({"verb": "recorder", "folder": rec_dir}));

    ok(
        &e,
        json!({"verb": "vban", "direction": "out", "index": 0, "name": "LoopMix", "ip": "localhost"}),
    );
    set(&e, "vban.outstream[0].port", f64::from(port));
    set(&e, "vban.outstream[0].route", 1.0);
    set(&e, "vban.outstream[0].sr", 44_100.0);
    set(&e, "vban.outstream[0].channel", 2.0);
    set(&e, "vban.outstream[0].bit", 24.0);
    set(&e, "vban.outstream[0].quality", 1.0);
    set(&e, "vban.outstream[0].on", 1.0);

    ok(
        &e,
        json!({"verb": "vban", "direction": "in", "index": 0, "name": "LoopMix", "ip": "127.0.0.1"}),
    );
    set(&e, "vban.instream[0].port", f64::from(port));
    set(&e, "vban.instream[0].route", 2.0);
    set(&e, "vban.instream[0].quality", 1.0);
    set(&e, "vban.instream[0].on", 1.0);

    set(&e, "vban.Enable", 1.0);

    ok(&e, json!({"verb": "player", "file": wav, "action": "play"}));
    ok(&e, json!({"verb": "record", "action": "start"}));

    wait_until(Duration::from_secs(3), || {
        let st = ok(&e, json!({"verb": "status"}));
        let ins = &st["vban"]["instreams"][0];
        let outs = &st["vban"]["outstreams"][0];
        ins["state"] == "running"
            && ins["packets"].as_u64().unwrap_or(0) >= 20
            && outs["packets"].as_u64().unwrap_or(0) >= 20
            && st["recorder"]["seconds"].as_f64().unwrap_or(0.0) >= 0.7
    });

    ok(&e, json!({"verb": "record", "action": "stop"}));
    let st = ok(&e, json!({"verb": "status"}));
    let ins = &st["vban"]["instreams"][0];
    let outs = &st["vban"]["outstreams"][0];
    assert_eq!(ins["error"], false, "{ins}");
    assert_eq!(ins["rate"], 44_100);
    assert_eq!(ins["channels"], 2);
    assert_eq!(ins["bit"], 24);
    assert_eq!(outs["error"], false, "{outs}");

    let files = st["recorder"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let mut r = Reader::open(BufReader::new(File::open(files[0].as_str().unwrap()).unwrap())).unwrap();
    let mut buf = vec![[0.0; 8]; r.frames() as usize];
    let n = r.read(&mut buf).unwrap();
    let ch0 = channel(&buf[..n], 0);
    // Skip initial jitter-buffer silence and inspect a settled 1024-frame window.
    let tail = &ch0[ch0.len() - 1024..];
    let amp = tone(tail, 1000.0, 48_000.0);
    let res = residual(tail, 1000.0, 48_000.0);
    assert!((amp - 0.25).abs() < 0.02, "got tone amplitude {amp}");
    assert!(res < 0.005, "unexpected distortion/noise {res}");
}

#[test]
fn error_lights_and_settings_persistence() {
    let dir = Folder::new("errors");
    let port = free_udp_port();
    let (e, _) = Engine::start(&dir.0).unwrap();

    // Missing name triggers error light on instream; missing IP triggers error light on outstream.
    set(&e, "vban.Enable", 1.0);
    set(&e, "vban.instream[0].port", f64::from(port));
    set(&e, "vban.instream[0].on", 1.0);
    set(&e, "vban.outstream[0].on", 1.0);
    ok(
        &e,
        json!({"verb": "vban", "direction": "out", "index": 0, "name": "OutOnly"}),
    );

    wait_until(Duration::from_secs(2), || {
        let vb = ok(&e, json!({"verb": "status"}))["vban"].clone();
        vb["instreams"][0]["state"] == "error"
            && vb["instreams"][0]["error"] == true
            && vb["outstreams"][0]["state"] == "error"
            && vb["outstreams"][0]["error"] == true
    });

    // Fix instream[0] and inject a packet loss gap (counter 0 -> counter 5).
    set(&e, "vban.outstream[0].on", 0.0);
    ok(
        &e,
        json!({"verb": "vban", "direction": "in", "index": 0, "name": "GapTest", "ip": "127.0.0.1"}),
    );
    // The receiver binds asynchronously. Both packets must reach the new socket.
    wait_until(Duration::from_secs(2), || {
        ok(&e, json!({"verb": "status"}))["vban"]["instreams"][0]["state"] == "waiting"
    });

    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let name = StreamName::new("GapTest").unwrap();
    let frames: [Frame; 32] = [[0.1; 8]; 32];
    let mut pkt = [0u8; MAX_PACKET_SIZE];
    for seq in [0u32, 5u32] {
        let n = encode_pcm_packet(name, 48_000, 2, DataType::Int16, seq, &frames, &mut pkt).unwrap();
        sock.send_to(&pkt[..n], ("127.0.0.1", port)).unwrap();
        std::thread::sleep(Duration::from_millis(15));
    }

    wait_until(Duration::from_secs(2), || {
        let status = ok(&e, json!({"verb": "status"}));
        let streams = &status["vban"]["discovered"];
        if streams[0]["name"] != "GapTest" || streams[0]["ip"] != "127.0.0.1" || streams[0]["port"] != port {
            return false;
        }
        let ins = &status["vban"]["instreams"][0];
        ins["packets"].as_u64().unwrap_or(0) >= 2 && ins["errors"].as_u64().unwrap_or(0) >= 1 && ins["error"] == true
    });

    // Verify settings round-trip across restart.
    set(&e, "vban.outstream[3].sr", 96_000.0);
    set(&e, "vban.outstream[3].channel", 8.0);
    set(&e, "vban.outstream[3].bit", 24.0);
    set(&e, "vban.outstream[3].quality", 4.0);
    ok(
        &e,
        json!({"verb": "vban", "direction": "out", "index": 3, "name": "Surround", "ip": "127.0.0.2"}),
    );
    let saved = e.saved();
    drop(e);

    let (e2, _) = Engine::start(&dir.0).unwrap();
    assert_eq!(e2.saved(), saved);
    assert_eq!(
        ask(&e2, json!({"verb": "get", "name": "vban.outstream[3].sr"}))["value"],
        96_000.0
    );
    assert_eq!(
        ask(&e2, json!({"verb": "get", "name": "vban.outstream[3].channel"}))["value"],
        8.0
    );
    assert_eq!(
        ask(&e2, json!({"verb": "get", "name": "vban.outstream[3].bit"}))["value"],
        24.0
    );
    assert_eq!(
        ask(&e2, json!({"verb": "get", "name": "vban.outstream[3].quality"}))["value"],
        4.0
    );
    assert_eq!(
        ask(&e2, json!({"verb": "get", "name": "vban.outstream[3].route"}))["value"],
        3.0
    );
}

#[test]
fn supports_rates_11_to_96_khz_8_channels_and_quality_levels() {
    let dir = Folder::new("formats");
    let (e, _) = Engine::start(&dir.0).unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = sock.local_addr().unwrap().port();
    sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

    set(&e, "vban.Enable", 1.0);
    for (idx, (sr, ch, bit, q)) in [(11_025, 1, 16, 0), (96_000, 8, 24, 4)].into_iter().enumerate() {
        ok(
            &e,
            json!({"verb": "vban", "direction": "out", "index": idx, "name": format!("Fmt{idx}"), "ip": "127.0.0.1"}),
        );
        set(&e, &format!("vban.outstream[{idx}].port"), f64::from(port));
        set(&e, &format!("vban.outstream[{idx}].sr"), f64::from(sr));
        set(&e, &format!("vban.outstream[{idx}].channel"), f64::from(ch));
        set(&e, &format!("vban.outstream[{idx}].bit"), f64::from(bit));
        set(&e, &format!("vban.outstream[{idx}].quality"), f64::from(q));
        set(&e, &format!("vban.outstream[{idx}].on"), 1.0);
    }

    let mut seen = [false; 2];
    let mut buf = [0u8; MAX_PACKET_SIZE + 64];
    let deadline = Instant::now() + Duration::from_secs(3);
    while (!seen[0] || !seen[1]) && Instant::now() < deadline {
        if let Ok((n, _)) = sock.recv_from(&mut buf)
            && let Ok(echoline_vban::Packet::Audio(a)) = echoline_vban::Packet::parse(&buf[..n])
        {
            if a.stream_name.as_str() == "Fmt0" {
                assert_eq!((a.sample_rate, a.channels, a.data_type), (11_025, 1, DataType::Int16));
                seen[0] = true;
            } else if a.stream_name.as_str() == "Fmt1" {
                assert_eq!((a.sample_rate, a.channels, a.data_type), (96_000, 8, DataType::Int24));
                seen[1] = true;
            }
        }
    }
    assert!(seen[0] && seen[1], "missing stream packet: {seen:?}");
}
