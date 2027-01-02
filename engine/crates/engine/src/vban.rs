//! VBAN network audio transport: 8 incoming and 8 outgoing PCM streams over UDP.
//!
//! Disabled by default (`vban.Enable = 0`): while off, no UDP sockets are bound and no packets are
//! sent or accepted.

use crate::config::VbanSaved;
use crate::core::lock;
use crate::graph::{SlotEnd, VBAN_STREAMS, VbanInSlot, VbanOutSlot};
use echoline_dsp::Frame;
use echoline_io::link::{LinkReader, LinkStats, LinkWriter, link};
use echoline_io::time::now;
use echoline_mixer::{P, State};
use echoline_vban::audio::{decode_pcm_into, encode_pcm_packet, max_frames_per_packet};
use echoline_vban::{DataType, MAX_PACKET_SIZE, MAX_SAMPLES_PER_PACKET, Packet, StreamName};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Jitter buffer target per VBAN network quality level (0 = Fast .. 4 = Very Slow).
const QUALITY_MS: [u32; 5] = [5, 12, 25, 50, 100];
/// Target frames per outgoing packet per quality level (capped by `max_frames_per_packet`).
const OUT_PACKET_FRAMES: [usize; 5] = [64, 128, 192, 256, 256];
/// Supported outgoing VBAN sample rates between 11025 and 96000 Hz.
const OUT_RATES: [u32; 11] = [
    11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200, 96_000,
];
/// How long an error light stays lit after a packet loss or link glitch.
const ERROR_HOLD: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
struct InSpec {
    on: bool,
    name: String,
    ip: String,
    port: u16,
    quality: usize,
    route: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OutSpec {
    on: bool,
    name: String,
    ip: String,
    port: u16,
    quality: usize,
    route: usize,
    sr: u32,
    channels: usize,
    bit: u16,
}

#[derive(Clone, Debug, Default)]
struct StreamStatus {
    on: bool,
    state: String,
    error: bool,
    errors: u64,
    packets: u64,
    rate: u32,
    channels: usize,
    bit: u16,
    route: usize,
    name: String,
    ip: String,
    port: u16,
    quality: usize,
    last_error: Option<String>,
}

impl StreamStatus {
    fn off(route: usize, port: u16, quality: usize, name: &str, ip: &str) -> Self {
        Self {
            on: false,
            state: "off".into(),
            error: false,
            errors: 0,
            packets: 0,
            rate: 0,
            channels: 0,
            bit: 0,
            route,
            name: name.into(),
            ip: ip.into(),
            port,
            quality,
            last_error: None,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "on": self.on,
            "state": self.state,
            "error": self.error,
            "errors": self.errors,
            "packets": self.packets,
            "rate": self.rate,
            "channels": self.channels,
            "bit": self.bit,
            "route": self.route,
            "name": self.name,
            "ip": self.ip,
            "port": self.port,
            "quality": self.quality,
            "lastError": self.last_error,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Desired {
    enabled: bool,
    mix_rate: u32,
    mix_block: usize,
    instreams: [InSpec; VBAN_STREAMS],
    outstreams: [OutSpec; VBAN_STREAMS],
}

impl Default for Desired {
    fn default() -> Self {
        Self {
            enabled: false,
            mix_rate: 48_000,
            mix_block: 480,
            instreams: std::array::from_fn(|i| InSpec {
                on: false,
                name: String::new(),
                ip: String::new(),
                port: 6980,
                quality: 1,
                route: i,
            }),
            outstreams: std::array::from_fn(|i| OutSpec {
                on: false,
                name: String::new(),
                ip: String::new(),
                port: 6980,
                quality: 1,
                route: i,
                sr: 48_000,
                channels: 2,
                bit: 16,
            }),
        }
    }
}

struct Shared {
    stop: AtomicBool,
    generation: AtomicU32,
    desired: Mutex<Desired>,
    in_status: Mutex<[StreamStatus; VBAN_STREAMS]>,
    discovered: Mutex<Vec<HeardStream>>,
    messages: Mutex<VecDeque<Value>>,
    sequence: [AtomicU32; VBAN_STREAMS],
    out_status: Mutex<[StreamStatus; VBAN_STREAMS]>,
}

pub struct Vban {
    shared: Arc<Shared>,
    rx_thread: Option<JoinHandle<()>>,
    tx_thread: Option<JoinHandle<()>>,
}

impl Vban {
    pub fn new(ends_in: Vec<SlotEnd<VbanInSlot>>, ends_out: Vec<SlotEnd<VbanOutSlot>>) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            generation: AtomicU32::new(0),
            desired: Mutex::new(Desired::default()),
            in_status: Mutex::new(std::array::from_fn(|i| StreamStatus::off(i, 6980, 1, "", ""))),
            discovered: Mutex::new(Vec::new()),
            messages: Mutex::new(VecDeque::new()),
            sequence: std::array::from_fn(|_| AtomicU32::new(0)),
            out_status: Mutex::new(std::array::from_fn(|i| StreamStatus::off(i, 6980, 1, "", ""))),
        });
        let s_rx = shared.clone();
        let rx_thread = std::thread::Builder::new()
            .name("Echoline VBAN In".into())
            .spawn(move || rx_loop(&s_rx, ends_in))
            .ok();
        let s_tx = shared.clone();
        let tx_thread = std::thread::Builder::new()
            .name("Echoline VBAN Out".into())
            .spawn(move || tx_loop(&s_tx, ends_out))
            .ok();
        Self {
            shared,
            rx_thread,
            tx_thread,
        }
    }

    pub fn sync(&self, state: &State, names: &VbanSaved, mix_rate: u32, mix_block: usize) {
        let desired = Desired {
            enabled: state.get(P::VbanEnable.id(&[])) != 0.0,
            mix_rate: mix_rate.max(1),
            mix_block: mix_block.max(1),
            instreams: std::array::from_fn(|i| InSpec {
                on: state.get(P::VbanInOn.id(&[i])) != 0.0,
                name: names.instreams[i].name.clone(),
                ip: names.instreams[i].ip.clone(),
                port: state.get(P::VbanInPort.id(&[i])).round() as u16,
                quality: (state.get(P::VbanInQuality.id(&[i])).round() as usize).min(4),
                route: (state.get(P::VbanInRoute.id(&[i])).round() as usize).min(7),
            }),
            outstreams: std::array::from_fn(|i| OutSpec {
                on: state.get(P::VbanOutOn.id(&[i])) != 0.0,
                name: names.outstreams[i].name.clone(),
                ip: names.outstreams[i].ip.clone(),
                port: state.get(P::VbanOutPort.id(&[i])).round() as u16,
                quality: (state.get(P::VbanOutQuality.id(&[i])).round() as usize).min(4),
                route: (state.get(P::VbanOutRoute.id(&[i])).round() as usize).min(7),
                sr: snap_out_rate(state.get(P::VbanOutSr.id(&[i])).round() as u32),
                channels: (state.get(P::VbanOutChannel.id(&[i])).round() as usize).clamp(1, 8),
                bit: if state.get(P::VbanOutBit.id(&[i])) >= 24.0 {
                    24
                } else {
                    16
                },
            }),
        };
        let mut cur = lock(&self.shared.desired);
        if *cur != desired {
            self.shared.generation.fetch_add(1, Release);
            if !desired.enabled || cur.instreams != desired.instreams {
                lock(&self.shared.messages).clear();
                lock(&self.shared.discovered).clear();
            }
            *cur = desired;
            drop(cur);
            self.unpark();
        }
    }

    /// Local controller only. The destination comes from a configured stream.
    pub fn send_message(&self, index: usize, channel: u8, data: &Value) -> Result<(), String> {
        use echoline_vban::{SerialKind, TextEncoding, encode_serial_packet, encode_text_packet};
        let spec = {
            let desired = lock(&self.shared.desired);
            let spec = desired.outstreams.get(index).ok_or("Unknown output.")?;
            if !desired.enabled || !spec.on {
                return Err("Enable VBAN and this output first.".into());
            }
            spec.clone()
        };
        let name = StreamName::new(&spec.name).map_err(|_| "Invalid output name.")?;
        let seq = self.shared.sequence[index].fetch_add(1, Relaxed);
        let mut buf = [0; MAX_PACKET_SIZE];
        let len = if let Some(text) = data.as_str() {
            encode_text_packet(name, 115_200, TextEncoding::Utf8, channel, seq, text, &mut buf)
        } else {
            let bytes: Vec<u8> = serde_json::from_value(data.clone()).map_err(|_| "Expected text or MIDI bytes.")?;
            encode_serial_packet(name, 31_250, SerialKind::Midi, channel, seq, &bytes, &mut buf)
        }
        .map_err(|e| format!("Invalid VBAN message: {e:?}"))?;
        let target = resolve_output(&spec).ok_or("Cannot resolve the output host.")?;
        let current = lock(&self.shared.desired);
        if current.outstreams[index] != spec || !current.enabled {
            return Err("The output changed.".into());
        }
        let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
        socket.set_broadcast(true).map_err(|e| e.to_string())?;
        socket
            .send_to(&buf[..len], (target, spec.port))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn receive_message(&self) -> Value {
        lock(&self.shared.messages).pop_front().unwrap_or(Value::Null)
    }

    pub fn status(&self) -> Value {
        let enabled = lock(&self.shared.desired).enabled;
        let discovered: Vec<Value> = if enabled {
            lock(&self.shared.discovered)
                .iter()
                .filter(|stream| stream.last.elapsed() < Duration::from_secs(5))
                .map(|stream| {
                    json!({
                        "ip": stream.ip, "port": stream.port, "name": stream.name,
                        "rate": stream.rate, "channels": stream.channels
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let instreams: Vec<Value> = lock(&self.shared.in_status).iter().map(StreamStatus::to_json).collect();
        let outstreams: Vec<Value> = lock(&self.shared.out_status)
            .iter()
            .map(StreamStatus::to_json)
            .collect();
        json!({
            "enabled": enabled,
            "discovered": discovered,
            "instreams": instreams,
            "outstreams": outstreams,
        })
    }

    pub fn close(&mut self) {
        self.shared.stop.store(true, Release);
        self.unpark();
        if let Some(t) = self.rx_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.tx_thread.take() {
            let _ = t.join();
        }
    }

    fn unpark(&self) {
        if let Some(t) = &self.rx_thread {
            t.thread().unpark();
        }
        if let Some(t) = &self.tx_thread {
            t.thread().unpark();
        }
    }
}

impl Drop for Vban {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn snap_out_rate(hz: u32) -> u32 {
    OUT_RATES
        .iter()
        .copied()
        .min_by_key(|&r| r.abs_diff(hz))
        .unwrap_or(48_000)
}

fn data_type_bits(dt: DataType) -> u16 {
    match dt {
        DataType::Byte8 => 8,
        DataType::Int16 => 16,
        DataType::Int24 => 24,
        DataType::Int32 | DataType::Float32 => 32,
        DataType::Float64 => 64,
        DataType::Bits12 => 12,
        DataType::Bits10 => 10,
    }
}

struct ActiveRx {
    spec: InSpec,
    filter_ip: Option<IpAddr>,
    writer: Option<LinkWriter>,
    stats: Option<Arc<LinkStats>>,
    last_underruns: u64,
    stream_rate: u32,
    channels: usize,
    bit: u16,
    next_counter: Option<u32>,
    packets: u64,
    errors: u64,
    last_error_at: Option<Instant>,
    last_packet_at: Option<Instant>,
    config_error: Option<String>,
}

impl ActiveRx {
    fn new(spec: InSpec) -> Self {
        let mut config_error = None;
        if spec.on {
            if spec.name.is_empty() {
                config_error = Some("Missing stream name.".into());
            } else if StreamName::new(&spec.name).is_err() {
                config_error = Some("Invalid stream name.".into());
            }
        }
        let filter_ip = if !spec.on || spec.ip.is_empty() || spec.ip == "0.0.0.0" {
            None
        } else {
            match spec.ip.parse::<IpAddr>() {
                Ok(ip) => Some(ip),
                Err(_) => {
                    config_error = Some(format!("Invalid IP '{}'.", spec.ip));
                    None
                }
            }
        };
        Self {
            spec,
            filter_ip,
            writer: None,
            stats: None,
            last_underruns: 0,
            stream_rate: 0,
            channels: 0,
            bit: 0,
            next_counter: None,
            packets: 0,
            errors: 0,
            last_error_at: None,
            last_packet_at: None,
            config_error,
        }
    }

    fn status(&self, enabled: bool, bind_error: Option<&str>) -> StreamStatus {
        if !enabled || !self.spec.on {
            return StreamStatus::off(
                self.spec.route,
                self.spec.port,
                self.spec.quality,
                &self.spec.name,
                &self.spec.ip,
            );
        }
        let err_msg = self.config_error.as_deref().or(bind_error);
        let recent_err = self.last_error_at.is_some_and(|t| t.elapsed() < ERROR_HOLD);
        let active = self
            .last_packet_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        let (state, error) = if err_msg.is_some() {
            ("error".into(), true)
        } else if recent_err {
            (if active { "running" } else { "waiting" }.into(), true)
        } else if active {
            ("running".into(), false)
        } else {
            ("waiting".into(), false)
        };
        StreamStatus {
            on: true,
            state,
            error,
            errors: self.errors,
            packets: self.packets,
            rate: self.stream_rate,
            channels: self.channels,
            bit: self.bit,
            route: self.spec.route,
            name: self.spec.name.clone(),
            ip: self.spec.ip.clone(),
            port: self.spec.port,
            quality: self.spec.quality,
            last_error: self.config_error.clone().or_else(|| bind_error.map(str::to_string)),
        }
    }
}

fn resolve_output(spec: &OutSpec) -> Option<IpAddr> {
    (spec.ip.as_str(), spec.port)
        .to_socket_addrs()
        .ok()?
        .find(SocketAddr::is_ipv4)
        .map(|addr| addr.ip())
}

/// Only a configured literal sender can deliver data, even when audio accepts any source.
/// Messages stay inert until a local client reads them. Never execute incoming text.
fn accept_message(s: &Shared, desired: &Desired, generation: u32, ip: IpAddr, port: u16, packet: Packet<'_>) {
    let (name, channel, frame) = match &packet {
        Packet::Text(p) => (p.stream_name, p.channel, p.frame_counter),
        Packet::Serial(p) if p.kind == echoline_vban::SerialKind::Midi => (p.stream_name, p.channel, p.frame_counter),
        _ => return,
    };
    let Some(index) = desired.instreams.iter().position(|input| {
        input.on && input.port == port && input.name == name.as_str() && input.ip.parse::<IpAddr>() == Ok(ip)
    }) else {
        return;
    };
    let Ok(mut messages) = s.messages.try_lock() else {
        return;
    };
    if s.generation.load(Acquire) != generation {
        return;
    }
    let data = match packet {
        Packet::Text(p) => json!(p.text),
        Packet::Serial(p) => json!(p.payload),
        _ => return,
    };
    if messages.len() == 64 {
        messages.pop_front();
    }
    messages.push_back(json!({"index": index, "ip": ip, "channel": channel, "frame": frame, "data": data}));
}

struct HeardStream {
    ip: IpAddr,
    port: u16,
    name: String,
    rate: u32,
    channels: usize,
    last: Instant,
}

fn rx_loop(s: &Shared, mut ends: Vec<SlotEnd<VbanInSlot>>) {
    let mut generation = u32::MAX;
    let mut desired = Desired::default();
    let mut sockets: HashMap<u16, Result<UdpSocket, String>> = HashMap::new();
    let mut slots: [ActiveRx; VBAN_STREAMS] = std::array::from_fn(|i| ActiveRx::new(desired.instreams[i].clone()));
    let mut buf = [0u8; MAX_PACKET_SIZE + 64];
    let mut frames: [Frame; MAX_SAMPLES_PER_PACKET] = [[0.0; 8]; MAX_SAMPLES_PER_PACKET];
    let mut last_status = Instant::now();

    while !s.stop.load(Acquire) {
        let cur_gen = s.generation.load(Acquire);
        if cur_gen != generation {
            generation = cur_gen;
            let new_desired = lock(&s.desired).clone();
            let mix_changed = new_desired.mix_rate != desired.mix_rate || new_desired.mix_block != desired.mix_block;
            let was_enabled = desired.enabled;
            desired = new_desired;

            if !desired.enabled {
                sockets.clear();
                lock(&s.discovered).clear();
                for (i, end) in ends.iter_mut().enumerate() {
                    end.send(None);
                    slots[i] = ActiveRx::new(desired.instreams[i].clone());
                }
                publish_rx_status(s, &slots, &desired, &sockets);
                std::thread::park();
                continue;
            }

            // Close unused sockets and open newly needed ports.
            let wanted_ports: Vec<u16> = desired
                .instreams
                .iter()
                .filter(|sp| sp.on && !sp.name.is_empty())
                .map(|sp| sp.port)
                .collect();
            sockets.retain(|p, _| wanted_ports.contains(p));
            for port in wanted_ports {
                sockets
                    .entry(port)
                    .or_insert_with(|| UdpSocket::bind(("0.0.0.0", port)).map_err(|e| format!("UDP bind {port}: {e}")));
            }
            // With one active port we can block on `recv_from` with a short timeout so packets
            // wake us immediately without 15 ms OS timer jitter.
            let single_socket = sockets.values().filter(|r| r.is_ok()).count() == 1;
            for sock in sockets.values().flatten() {
                if single_socket {
                    let _ = sock.set_nonblocking(false);
                    let _ = sock.set_read_timeout(Some(Duration::from_millis(10)));
                } else {
                    let _ = sock.set_nonblocking(true);
                }
            }

            for (i, end) in ends.iter_mut().enumerate() {
                let spec = &desired.instreams[i];
                let rebuild = !was_enabled || mix_changed || slots[i].spec != *spec;
                if rebuild {
                    end.send(None);
                    slots[i] = ActiveRx::new(spec.clone());
                }
            }
            publish_rx_status(s, &slots, &desired, &sockets);
        }

        if !desired.enabled {
            std::thread::park();
            continue;
        }

        let mut received_any = false;
        let mix_rate = desired.mix_rate;
        let mix_block = desired.mix_block;

        let single_socket = sockets.values().filter(|r| r.is_ok()).count() == 1;
        for (&port, sock_res) in &sockets {
            let Ok(sock) = sock_res else { continue };
            loop {
                if s.stop.load(Acquire) || s.generation.load(Acquire) != generation {
                    break;
                }
                match sock.recv_from(&mut buf) {
                    Ok((len, src)) => {
                        received_any = true;
                        let pkt = match Packet::parse(&buf[..len]) {
                            Ok(Packet::Audio(pkt)) => pkt,
                            Ok(other) => {
                                accept_message(s, &desired, generation, src.ip(), port, other);
                                continue;
                            }
                            Err(_) => continue,
                        };
                        // Observe only ports already open, without waiting on status readers.
                        if let Ok(mut streams) = s.discovered.try_lock() {
                            if s.generation.load(Acquire) != generation {
                                break;
                            }
                            let name = pkt.stream_name.as_str();
                            if let Some(entry) = streams
                                .iter_mut()
                                .find(|h| h.ip == src.ip() && h.port == port && h.name == name)
                            {
                                entry.last = Instant::now();
                                entry.rate = pkt.sample_rate;
                                entry.channels = pkt.channels;
                            } else {
                                streams.retain(|h| h.last.elapsed() < Duration::from_secs(5));
                                if streams.len() < 32 {
                                    streams.push(HeardStream {
                                        ip: src.ip(),
                                        port,
                                        name: name.to_owned(),
                                        rate: pkt.sample_rate,
                                        channels: pkt.channels,
                                        last: Instant::now(),
                                    });
                                }
                            }
                        }
                        let t_now = now();
                        for (i, slot) in slots.iter_mut().enumerate() {
                            if !slot.spec.on || slot.config_error.is_some() || slot.spec.port != port {
                                continue;
                            }
                            if slot.spec.name != pkt.stream_name.as_str() {
                                continue;
                            }
                            if slot.filter_ip.is_some_and(|ip| ip != src.ip()) {
                                continue;
                            }
                            let Ok(n) = decode_pcm_into(&pkt, &mut frames) else {
                                slot.errors += 1;
                                slot.last_error_at = Some(Instant::now());
                                continue;
                            };

                            // Detect dropped or out-of-order packets.
                            if let Some(expected) = slot.next_counter
                                && pkt.frame_counter != expected
                            {
                                slot.errors += 1;
                                slot.last_error_at = Some(Instant::now());
                            }
                            slot.next_counter = Some(pkt.frame_counter.wrapping_add(1));

                            if slot.writer.is_none() || slot.stream_rate != pkt.sample_rate {
                                let in_rate = f64::from(pkt.sample_rate);
                                let q_frames =
                                    (f64::from(QUALITY_MS[slot.spec.quality]) * in_rate / 1000.0).ceil() as usize;
                                let mix_frames = (mix_block as f64 * in_rate / f64::from(mix_rate)).ceil() as usize;
                                let min_frames = n * 2 + mix_frames * 2;
                                let delay = q_frames + min_frames;
                                let (writer, reader) = link(in_rate, f64::from(mix_rate), delay);
                                slot.stats = Some(writer.stats());
                                slot.last_underruns = 0;
                                slot.writer = Some(writer);
                                slot.stream_rate = pkt.sample_rate;
                                ends[i].send(Some(VbanInSlot {
                                    strip: slot.spec.route,
                                    link: reader,
                                }));
                            }

                            if let Some(w) = &mut slot.writer {
                                w.write(&frames[..n], t_now);
                            }
                            slot.packets += 1;
                            slot.channels = pkt.channels;
                            slot.bit = data_type_bits(pkt.data_type);
                            slot.last_packet_at = Some(Instant::now());
                        }
                        if single_socket && last_status.elapsed() >= Duration::from_millis(50) {
                            last_status = Instant::now();
                            publish_rx_status(s, &slots, &desired, &sockets);
                        }
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                    Err(_) => break,
                }
            }
        }

        // Track link underruns for error lights.
        for slot in &mut slots {
            if let Some(stats) = &slot.stats {
                let u = stats.underruns.load(Relaxed);
                if u > slot.last_underruns {
                    slot.errors += u - slot.last_underruns;
                    slot.last_underruns = u;
                    slot.last_error_at = Some(Instant::now());
                }
            }
        }

        if last_status.elapsed() >= Duration::from_millis(50) {
            last_status = Instant::now();
            publish_rx_status(s, &slots, &desired, &sockets);
        }

        if !received_any && !single_socket {
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }

    for end in &mut ends {
        end.send(None);
    }
}

fn publish_rx_status(
    s: &Shared,
    slots: &[ActiveRx; VBAN_STREAMS],
    desired: &Desired,
    sockets: &HashMap<u16, Result<UdpSocket, String>>,
) {
    let mut st = lock(&s.in_status);
    for (i, slot) in slots.iter().enumerate() {
        let bind_err = sockets
            .get(&slot.spec.port)
            .and_then(|r| r.as_ref().err())
            .map(String::as_str);
        st[i] = slot.status(desired.enabled, bind_err);
    }
}

struct ActiveTx {
    spec: OutSpec,
    dest: Option<SocketAddr>,
    stream_name: Option<StreamName>,
    reader: Option<LinkReader>,
    stats: Option<Arc<LinkStats>>,
    last_dropped: u64,
    packet_frames: usize,
    data_type: DataType,
    frame_counter: u32,
    due: f64,
    packets: u64,
    errors: u64,
    last_error_at: Option<Instant>,
    config_error: Option<String>,
}

impl ActiveTx {
    fn new(spec: OutSpec, mix_rate: u32, mix_block: usize, end: &mut SlotEnd<VbanOutSlot>, enabled: bool) -> Self {
        if !enabled || !spec.on {
            end.send(None);
            return Self {
                spec,
                dest: None,
                stream_name: None,
                reader: None,
                stats: None,
                last_dropped: 0,
                packet_frames: 128,
                data_type: DataType::Int16,
                frame_counter: 0,
                due: 0.0,
                packets: 0,
                errors: 0,
                last_error_at: None,
                config_error: None,
            };
        }

        let stream_name = if spec.name.is_empty() {
            None
        } else {
            StreamName::new(&spec.name).ok()
        };
        let dest_ip = if spec.ip.is_empty() {
            None
        } else {
            resolve_output(&spec)
        };
        let config_error = if stream_name.is_none() {
            Some("Missing or invalid stream name.".into())
        } else if dest_ip.is_none() {
            Some("Missing or invalid destination IP.".into())
        } else {
            None
        };

        if let (Some(sn), Some(ip), None) = (stream_name, dest_ip, config_error.as_ref()) {
            let data_type = if spec.bit >= 24 {
                DataType::Int24
            } else {
                DataType::Int16
            };
            let max_pkt = max_frames_per_packet(spec.channels, data_type).unwrap_or(64);
            let packet_frames = OUT_PACKET_FRAMES[spec.quality].min(max_pkt).max(1);
            let q_frames = (f64::from(QUALITY_MS[spec.quality]) * f64::from(mix_rate) / 1000.0).ceil() as usize;
            let delay = q_frames + mix_block * 2 + packet_frames * 2;
            let (writer, reader) = link(f64::from(mix_rate), f64::from(spec.sr), delay);
            let stats = Some(writer.stats());
            end.send(Some(VbanOutSlot {
                bus: spec.route,
                link: writer,
            }));
            let port = spec.port;
            Self {
                spec,
                dest: Some(SocketAddr::new(ip, port)),
                stream_name: Some(sn),
                reader: Some(reader),
                stats,
                last_dropped: 0,
                packet_frames,
                data_type,
                frame_counter: 0,
                due: now(),
                packets: 0,
                errors: 0,
                last_error_at: None,
                config_error: None,
            }
        } else {
            end.send(None);
            Self {
                spec,
                dest: None,
                stream_name: None,
                reader: None,
                stats: None,
                last_dropped: 0,
                packet_frames: 128,
                data_type: DataType::Int16,
                frame_counter: 0,
                due: 0.0,
                packets: 0,
                errors: 0,
                last_error_at: None,
                config_error,
            }
        }
    }

    fn status(&self, enabled: bool, sock_err: Option<&str>) -> StreamStatus {
        if !enabled || !self.spec.on {
            return StreamStatus::off(
                self.spec.route,
                self.spec.port,
                self.spec.quality,
                &self.spec.name,
                &self.spec.ip,
            );
        }
        let err_msg = self.config_error.as_deref().or(sock_err);
        let recent_err = self.last_error_at.is_some_and(|t| t.elapsed() < ERROR_HOLD);
        let (state, error) = if err_msg.is_some() {
            ("error".into(), true)
        } else {
            ("running".into(), recent_err)
        };
        StreamStatus {
            on: true,
            state,
            error,
            errors: self.errors,
            packets: self.packets,
            rate: self.spec.sr,
            channels: self.spec.channels,
            bit: self.spec.bit,
            route: self.spec.route,
            name: self.spec.name.clone(),
            ip: self.spec.ip.clone(),
            port: self.spec.port,
            quality: self.spec.quality,
            last_error: self.config_error.clone().or_else(|| sock_err.map(str::to_string)),
        }
    }
}

fn tx_loop(s: &Shared, mut ends: Vec<SlotEnd<VbanOutSlot>>) {
    let mut generation = u32::MAX;
    let mut desired = Desired::default();
    let mut socket: Option<Result<UdpSocket, String>> = None;
    let mut slots: [ActiveTx; VBAN_STREAMS] = std::array::from_fn(|i| {
        ActiveTx::new(
            desired.outstreams[i].clone(),
            desired.mix_rate,
            desired.mix_block,
            &mut ends[i],
            false,
        )
    });
    let mut frames = [[0.0f32; 8]; MAX_SAMPLES_PER_PACKET];
    let mut pkt = [0u8; MAX_PACKET_SIZE];
    let mut last_status = Instant::now();
    let mut timer = HighResTimer::new();

    while !s.stop.load(Acquire) {
        let cur_gen = s.generation.load(Acquire);
        if cur_gen != generation {
            generation = cur_gen;
            let new_desired = lock(&s.desired).clone();
            let mix_changed = new_desired.mix_rate != desired.mix_rate || new_desired.mix_block != desired.mix_block;
            let was_enabled = desired.enabled;
            desired = new_desired;

            if !desired.enabled {
                socket = None;
                for (i, end) in ends.iter_mut().enumerate() {
                    slots[i] = ActiveTx::new(
                        desired.outstreams[i].clone(),
                        desired.mix_rate,
                        desired.mix_block,
                        end,
                        false,
                    );
                }
                publish_tx_status(s, &slots, &desired, None);
                std::thread::park();
                continue;
            }

            if socket.is_none() && desired.outstreams.iter().any(|o| o.on) {
                socket = Some(
                    UdpSocket::bind("0.0.0.0:0")
                        .and_then(|u| {
                            u.set_nonblocking(true)?;
                            u.set_broadcast(true)?;
                            Ok(u)
                        })
                        .map_err(|e| format!("UDP send socket: {e}")),
                );
            } else if !desired.outstreams.iter().any(|o| o.on) {
                socket = None;
            }

            for (i, end) in ends.iter_mut().enumerate() {
                let spec = &desired.outstreams[i];
                if !was_enabled || mix_changed || slots[i].spec != *spec {
                    slots[i] = ActiveTx::new(spec.clone(), desired.mix_rate, desired.mix_block, end, true);
                }
            }
            let sock_err = socket.as_ref().and_then(|r| r.as_ref().err()).map(String::as_str);
            publish_tx_status(s, &slots, &desired, sock_err);
        }

        if !desired.enabled || !desired.outstreams.iter().any(|o| o.on) {
            std::thread::park();
            continue;
        }

        let t_now = now();
        let mut next_due = t_now + 0.005;
        let sock_ok = socket.as_ref().and_then(|r| r.as_ref().ok());

        for slot in &mut slots {
            let (Some(reader), Some(dest), Some(name)) = (&mut slot.reader, slot.dest, slot.stream_name) else {
                continue;
            };
            let step = slot.packet_frames as f64 / f64::from(slot.spec.sr);
            if t_now - slot.due > 0.2 {
                slot.due = t_now;
            }
            while slot.due <= t_now {
                slot.due += step;
                let n = slot.packet_frames;
                reader.read(&mut frames[..n], slot.due);
                if let Some(sock) = sock_ok {
                    match encode_pcm_packet(
                        name,
                        slot.spec.sr,
                        slot.spec.channels,
                        slot.data_type,
                        slot.frame_counter,
                        &frames[..n],
                        &mut pkt,
                    ) {
                        Ok(len) => {
                            slot.frame_counter = slot.frame_counter.wrapping_add(1);
                            match sock.send_to(&pkt[..len], dest) {
                                Ok(_) => slot.packets += 1,
                                Err(_) => {
                                    slot.errors += 1;
                                    slot.last_error_at = Some(Instant::now());
                                }
                            }
                        }
                        Err(_) => {
                            slot.errors += 1;
                            slot.last_error_at = Some(Instant::now());
                        }
                    }
                }
            }
            if let Some(stats) = &slot.stats {
                let d = stats.dropped.load(Relaxed);
                if d > slot.last_dropped {
                    slot.errors += d - slot.last_dropped;
                    slot.last_dropped = d;
                    slot.last_error_at = Some(Instant::now());
                }
            }
            next_due = next_due.min(slot.due);
        }

        if last_status.elapsed() >= Duration::from_millis(50) {
            last_status = Instant::now();
            let sock_err = socket.as_ref().and_then(|r| r.as_ref().err()).map(String::as_str);
            publish_tx_status(s, &slots, &desired, sock_err);
        }

        let wait = (next_due - now()).clamp(0.0, 0.005);
        if wait > 0.0002 {
            timer.sleep(Duration::from_secs_f64(wait));
        }
    }

    for end in &mut ends {
        end.send(None);
    }
}

struct HighResTimer {
    #[cfg(windows)]
    handle: Option<windows::Win32::Foundation::HANDLE>,
}

impl HighResTimer {
    fn new() -> Self {
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::{
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, TIMER_ALL_ACCESS,
            };
            // SAFETY: null name/security creates an anonymous waitable timer owned by this struct.
            let handle = unsafe {
                CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
            }
            .ok();
            Self { handle }
        }
        #[cfg(not(windows))]
        Self {}
    }

    fn sleep(&mut self, d: Duration) {
        #[cfg(windows)]
        if let Some(h) = self.handle {
            use windows::Win32::System::Threading::{INFINITE, SetWaitableTimer, WaitForSingleObject};
            let due = -((d.as_nanos() / 100).max(1) as i64);
            // SAFETY: valid timer handle owned by `self`, no APC callback.
            unsafe {
                if SetWaitableTimer(h, &due, 0, None, None, false).is_ok() {
                    let _ = WaitForSingleObject(h, INFINITE);
                    return;
                }
            }
        }
        std::thread::sleep(d);
    }
}

#[cfg(windows)]
impl Drop for HighResTimer {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            // SAFETY: `h` was created by `CreateWaitableTimerExW` and is closed once here.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
    }
}

fn publish_tx_status(s: &Shared, slots: &[ActiveTx; VBAN_STREAMS], desired: &Desired, sock_err: Option<&str>) {
    let mut st = lock(&s.out_status);
    for (i, slot) in slots.iter().enumerate() {
        st[i] = slot.status(desired.enabled, sock_err);
    }
}
