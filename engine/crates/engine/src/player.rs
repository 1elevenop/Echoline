//! Plays audio files into the mixer buses on a worker thread.

use crate::graph::SlotEnd;
use crate::player_mf::MfDecoder;
use echoline_dsp::{CHANNELS, Frame};
use echoline_io::sinc::Sinc;
use echoline_record::Reader;
use rtrb::{Consumer, Producer, RingBuffer};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

const WAKE: Duration = Duration::from_millis(20);
const STEP_SECONDS: f64 = 5.0;

pub struct PlayerControl {
    pub playing: AtomicBool,
    pub played_frames: AtomicU64,
    pub eof_seen: AtomicBool,
}

/// The audio thread's end of the player stream.
pub struct PlayerReader {
    samples: Consumer<Frame>,
    eof_pushed: Arc<AtomicBool>,
    pub control: Arc<PlayerControl>,
}

impl PlayerReader {
    /// Fills `out` with queued player audio. Returns `false` when paused or stopped.
    /// Never allocates or blocks.
    pub fn read(&mut self, out: &mut [Frame]) -> bool {
        if !self.control.playing.load(Acquire) {
            return false;
        }
        let mut got = 0u64;
        for dst in out.iter_mut() {
            match self.samples.pop() {
                Ok(f) => {
                    *dst = f;
                    got += 1;
                }
                Err(_) => {
                    *dst = [0.0; CHANNELS];
                }
            }
        }
        self.control.played_frames.fetch_add(got, Relaxed);
        if got == 0 && self.eof_pushed.load(Acquire) {
            self.control.eof_seen.store(true, Release);
            self.control.playing.store(false, Release);
        }
        true
    }
}

pub fn player_stream(frames: usize) -> (Producer<Frame>, PlayerReader, Arc<AtomicBool>) {
    let (mut prod, mut cons) = RingBuffer::new(frames.max(512));
    // Touch all slots up front so Windows does not page-fault on the audio thread.
    if let Ok(all) = prod.write_chunk(prod.slots()) {
        all.commit_all();
    }
    if let Ok(all) = cons.read_chunk(cons.slots()) {
        all.commit_all();
    }
    let eof_pushed = Arc::new(AtomicBool::new(false));
    let control = Arc::new(PlayerControl {
        playing: AtomicBool::new(false),
        played_frames: AtomicU64::new(0),
        eof_seen: AtomicBool::new(false),
    });
    (
        prod,
        PlayerReader {
            samples: cons,
            eof_pushed: eof_pushed.clone(),
            control,
        },
        eof_pushed,
    )
}

enum Decoder {
    Lossless(Reader<BufReader<File>>),
    Mf(MfDecoder),
}

impl Decoder {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        match Reader::open(BufReader::new(file)) {
            Ok(r) => Ok(Self::Lossless(r)),
            Err(_) => Ok(Self::Mf(MfDecoder::open(path)?)),
        }
    }

    fn rate(&self) -> u32 {
        match self {
            Self::Lossless(r) => r.rate(),
            Self::Mf(m) => m.rate(),
        }
    }

    fn channels(&self) -> usize {
        match self {
            Self::Lossless(r) => r.channels(),
            Self::Mf(m) => m.channels(),
        }
    }

    fn duration_seconds(&self) -> f64 {
        match self {
            Self::Lossless(r) => r.frames() as f64 / f64::from(r.rate().max(1)),
            Self::Mf(m) => m.duration_seconds(),
        }
    }

    fn seek_seconds(&mut self, seconds: f64) -> io::Result<()> {
        match self {
            Self::Lossless(r) => {
                let frame = (seconds.max(0.0) * f64::from(r.rate())).round() as u64;
                r.seek(frame)
            }
            Self::Mf(m) => m.seek_seconds(seconds),
        }
    }

    fn read(&mut self, out: &mut [Frame]) -> io::Result<usize> {
        let ch = self.channels();
        let n = match self {
            Self::Lossless(r) => r.read(out)?,
            Self::Mf(m) => m.read(out)?,
        };
        if ch == 1 {
            for f in &mut out[..n] {
                f[1] = f[0];
            }
        }
        Ok(n)
    }
}

struct Convert {
    sinc: Sinc,
    ratio: f64,
    at: f64,
}

impl Convert {
    fn new(from: u32, to: u32) -> Self {
        let ratio = f64::from(from) / f64::from(to);
        Self {
            sinc: Sinc::new(ratio),
            ratio,
            at: 0.0,
        }
    }

    fn run(&mut self, x: &[Frame], out: &mut Vec<Frame>) {
        out.clear();
        for f in x {
            self.sinc.push(*f);
            while self.at < 1.0 {
                out.push(self.sinc.at(self.at));
                self.at += self.ratio;
            }
            self.at -= 1.0;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlayState {
    Empty,
    Stopped,
    Playing,
    Paused,
}

impl PlayState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Stopped => "stopped",
            Self::Playing => "playing",
            Self::Paused => "paused",
        }
    }
}

#[derive(Clone)]
struct StatusSnapshot {
    state: PlayState,
    file: Option<PathBuf>,
    position: f64,
    duration: f64,
    problem: Option<String>,
}

impl Default for StatusSnapshot {
    fn default() -> Self {
        Self {
            state: PlayState::Empty,
            file: None,
            position: 0.0,
            duration: 0.0,
            problem: None,
        }
    }
}

enum Cmd {
    Load(Option<PathBuf>, mpsc::SyncSender<Result<(), String>>),
    Action(Action, mpsc::SyncSender<Result<(), String>>),
    Goto(f64, mpsc::SyncSender<Result<(), String>>),
    Shutdown,
}

#[derive(Clone, Copy)]
pub enum Action {
    Play,
    Pause,
    Resume,
    Stop,
    Replay,
    Rew,
    Ff,
}

pub struct Player {
    tx: mpsc::Sender<Cmd>,
    wake: Thread,
    thread: Mutex<Option<JoinHandle<()>>>,
    status: Arc<Mutex<StatusSnapshot>>,
    loop_mode: Arc<AtomicBool>,
    play_on_load: Arc<AtomicBool>,
    mix_rate: Arc<AtomicU32>,
}

impl Player {
    pub fn new(graph: SlotEnd<PlayerReader>, initial_rate: u32) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(StatusSnapshot::default()));
        let loop_mode = Arc::new(AtomicBool::new(false));
        let play_on_load = Arc::new(AtomicBool::new(false));
        let mix_rate = Arc::new(AtomicU32::new(initial_rate.max(1)));
        let w_status = status.clone();
        let w_loop = loop_mode.clone();
        let w_play = play_on_load.clone();
        let w_rate = mix_rate.clone();
        let rate = initial_rate.max(1);
        let thread = std::thread::Builder::new()
            .name("Echoline player".into())
            .spawn(move || {
                Worker {
                    graph,
                    rx,
                    status: w_status,
                    loop_mode: w_loop,
                    play_on_load: w_play,
                    mix_rate: w_rate,
                    decoder: None,
                    file: None,
                    state: PlayState::Empty,
                    duration: 0.0,
                    problem: None,
                    producer: None,
                    ring_capacity: 0,
                    eof_pushed: Arc::new(AtomicBool::new(false)),
                    control: None,
                    base_seconds: 0.0,
                    active_rate: rate,
                    convert: None,
                    src_buf: vec![[0.0; CHANNELS]; 512],
                    conv_buf: Vec::new(),
                    eof: false,
                    shutdown: false,
                }
                .run()
            })
            .expect("spawn player thread");
        let wake = thread.thread().clone();
        Self {
            tx,
            wake,
            thread: Mutex::new(Some(thread)),
            status,
            loop_mode,
            play_on_load,
            mix_rate,
        }
    }

    pub fn sync(&self, mix_rate: u32, loop_on: bool, play_on_load: bool) {
        self.mix_rate.store(mix_rate.max(1), Relaxed);
        self.loop_mode.store(loop_on, Relaxed);
        self.play_on_load.store(play_on_load, Relaxed);
    }

    pub fn load(&self, path: Option<PathBuf>) -> Result<(), String> {
        self.call(|tx| Cmd::Load(path, tx))
    }

    pub fn action(&self, action: Action) -> Result<(), String> {
        self.call(|tx| Cmd::Action(action, tx))
    }

    pub fn goto(&self, seconds: f64) -> Result<(), String> {
        self.call(|tx| Cmd::Goto(seconds, tx))
    }

    fn call(&self, make: impl FnOnce(mpsc::SyncSender<Result<(), String>>) -> Cmd) -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx
            .send(make(tx))
            .map_err(|_| "The player is closed.".to_string())?;
        self.wake.unpark();
        rx.recv().map_err(|_| "The player did not answer.".to_string())?
    }

    pub fn status(&self) -> Value {
        let s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "state": s.state.as_str(),
            "file": s.file.as_ref().map(|f| f.to_string_lossy().into_owned()),
            "position": (s.position * 10.0).floor() / 10.0,
            "duration": (s.duration * 10.0).floor() / 10.0,
            "problem": s.problem,
        })
    }

    pub fn close(&self) {
        let _ = self.tx.send(Cmd::Shutdown);
        self.wake.unpark();
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.close();
    }
}

struct Worker {
    graph: SlotEnd<PlayerReader>,
    rx: mpsc::Receiver<Cmd>,
    status: Arc<Mutex<StatusSnapshot>>,
    loop_mode: Arc<AtomicBool>,
    play_on_load: Arc<AtomicBool>,
    mix_rate: Arc<AtomicU32>,
    decoder: Option<Decoder>,
    file: Option<PathBuf>,
    state: PlayState,
    duration: f64,
    problem: Option<String>,
    producer: Option<Producer<Frame>>,
    ring_capacity: usize,
    eof_pushed: Arc<AtomicBool>,
    control: Option<Arc<PlayerControl>>,
    base_seconds: f64,
    active_rate: u32,
    convert: Option<(u32, Convert)>,
    src_buf: Vec<Frame>,
    conv_buf: Vec<Frame>,
    eof: bool,
    shutdown: bool,
}

impl Worker {
    fn run(mut self) {
        while !self.shutdown {
            while let Ok(cmd) = self.rx.try_recv() {
                self.handle(cmd);
            }
            if self.shutdown {
                break;
            }
            if self.state == PlayState::Playing {
                self.step_playing();
            }
            self.publish_status();
            std::thread::park_timeout(WAKE);
        }
        self.graph.send(None);
        self.graph.collect();
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load(path, reply) => {
                let r = self.load(path);
                self.publish_status();
                let _ = reply.send(r);
            }
            Cmd::Action(a, reply) => {
                let r = self.run_action(a);
                self.publish_status();
                let _ = reply.send(r);
            }
            Cmd::Goto(sec, reply) => {
                let r = self.seek(sec);
                self.publish_status();
                let _ = reply.send(r);
            }
            Cmd::Shutdown => {
                if let Some(c) = &self.control {
                    c.playing.store(false, Release);
                }
                self.shutdown = true;
            }
        }
    }

    fn load(&mut self, path: Option<PathBuf>) -> Result<(), String> {
        let Some(path) = path else {
            if let Some(c) = &self.control {
                c.playing.store(false, Release);
            }
            self.graph.send(None);
            self.graph.collect();
            self.decoder = None;
            self.file = None;
            self.producer = None;
            self.control = None;
            self.state = PlayState::Empty;
            self.duration = 0.0;
            self.base_seconds = 0.0;
            self.problem = None;
            return Ok(());
        };
        let dec = Decoder::open(&path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        self.duration = dec.duration_seconds();
        self.decoder = Some(dec);
        self.file = Some(path);
        self.problem = None;
        let play = self.play_on_load.load(Relaxed);
        self.reset_stream(0.0, if play { PlayState::Playing } else { PlayState::Stopped })
    }

    fn run_action(&mut self, action: Action) -> Result<(), String> {
        match action {
            Action::Play | Action::Resume => {
                if self.decoder.is_none() {
                    return Err("No file is loaded.".into());
                }
                match self.state {
                    PlayState::Empty => Err("No file is loaded.".into()),
                    PlayState::Playing => Ok(()),
                    PlayState::Paused => {
                        if self.control.as_ref().is_some_and(|c| c.eof_seen.load(Acquire)) {
                            self.reset_stream(0.0, PlayState::Playing)
                        } else {
                            if let Some(c) = &self.control {
                                c.playing.store(true, Release);
                            }
                            self.state = PlayState::Playing;
                            Ok(())
                        }
                    }
                    PlayState::Stopped => self.reset_stream(self.base_seconds, PlayState::Playing),
                }
            }
            Action::Pause => match self.state {
                PlayState::Playing => {
                    if let Some(c) = &self.control {
                        c.playing.store(false, Release);
                    }
                    self.state = PlayState::Paused;
                    Ok(())
                }
                PlayState::Paused => Ok(()),
                _ => Err("Nothing is playing.".into()),
            },
            Action::Stop => {
                if self.decoder.is_none() {
                    return Ok(());
                }
                self.reset_stream(0.0, PlayState::Stopped)
            }
            Action::Replay => {
                if self.decoder.is_none() {
                    return Err("No file is loaded.".into());
                }
                self.reset_stream(0.0, PlayState::Playing)
            }
            Action::Rew => self.seek(self.current_position() - STEP_SECONDS),
            Action::Ff => self.seek(self.current_position() + STEP_SECONDS),
        }
    }

    fn seek(&mut self, target: f64) -> Result<(), String> {
        if self.decoder.is_none() {
            return Err("No file is loaded.".into());
        }
        let target = target.clamp(0.0, self.duration.max(0.0));
        let next = match self.state {
            PlayState::Playing => PlayState::Playing,
            PlayState::Paused => PlayState::Paused,
            _ => PlayState::Stopped,
        };
        self.reset_stream(target, next)
    }

    fn reset_stream(&mut self, target_seconds: f64, next_state: PlayState) -> Result<(), String> {
        if let Some(c) = &self.control {
            c.playing.store(false, Release);
        }
        let dec = self.decoder.as_mut().ok_or("No file is loaded.")?;
        dec.seek_seconds(target_seconds)
            .map_err(|e| format!("Cannot seek: {e}"))?;
        let rate = self.mix_rate.load(Relaxed).max(1);
        let (prod, reader, eof_pushed) = player_stream(rate as usize);
        let control = reader.control.clone();
        self.graph.send(Some(reader));
        self.graph.collect();

        self.ring_capacity = prod.slots();
        self.producer = Some(prod);
        self.eof_pushed = eof_pushed;
        self.control = Some(control.clone());
        self.base_seconds = target_seconds;
        self.active_rate = rate;
        self.convert = None;
        self.eof = false;
        self.problem = None;
        self.state = next_state;

        if next_state == PlayState::Playing {
            self.fill(rate as usize / 2);
            if self.state == PlayState::Playing {
                control.playing.store(true, Release);
            }
        }
        Ok(())
    }

    fn step_playing(&mut self) {
        let rate = self.mix_rate.load(Relaxed).max(1);
        if rate != self.active_rate {
            self.base_seconds = self.current_position();
            if let Some(c) = &self.control {
                c.played_frames.store(0, Relaxed);
            }
            self.active_rate = rate;
            self.convert = None;
        }
        if self.control.as_ref().is_some_and(|c| c.eof_seen.load(Acquire)) {
            let _ = self.reset_stream(0.0, PlayState::Stopped);
            return;
        }
        let want = (self.active_rate as usize / 2).max(512);
        self.fill(want);
    }

    fn fill(&mut self, target_buffered: usize) {
        let Some(dec) = &mut self.decoder else { return };
        let Some(prod) = &mut self.producer else { return };
        let mut looped_empty = false;
        while !self.eof {
            let buffered = self.ring_capacity.saturating_sub(prod.slots());
            if buffered >= target_buffered || prod.slots() < 512 {
                break;
            }
            match dec.read(&mut self.src_buf) {
                Ok(0) => {
                    if self.loop_mode.load(Relaxed) && !looped_empty {
                        if let Err(e) = dec.seek_seconds(0.0) {
                            self.problem = Some(format!("Playback stopped: {e}"));
                            self.eof = true;
                            self.eof_pushed.store(true, Release);
                            break;
                        }
                        self.convert = None;
                        looped_empty = true;
                        continue;
                    }
                    self.eof = true;
                    self.eof_pushed.store(true, Release);
                    break;
                }
                Ok(n) => {
                    looped_empty = false;
                    let src_rate = dec.rate();
                    let frames: &[Frame] = if src_rate == self.active_rate {
                        self.convert = None;
                        &self.src_buf[..n]
                    } else {
                        let (_, conv) = self
                            .convert
                            .get_or_insert_with(|| (src_rate, Convert::new(src_rate, self.active_rate)));
                        conv.run(&self.src_buf[..n], &mut self.conv_buf);
                        &self.conv_buf
                    };
                    for &f in frames {
                        if prod.push(f).is_err() {
                            break;
                        }
                    }
                }
                Err(e) => {
                    self.problem = Some(format!("Playback stopped: {e}"));
                    self.eof = true;
                    self.eof_pushed.store(true, Release);
                    break;
                }
            }
        }
    }

    fn current_position(&self) -> f64 {
        let played = self.control.as_ref().map_or(0, |c| c.played_frames.load(Relaxed));
        let pos = self.base_seconds + played as f64 / f64::from(self.active_rate.max(1));
        if self.duration > 0.0 {
            if self.loop_mode.load(Relaxed) && matches!(self.state, PlayState::Playing | PlayState::Paused) {
                pos % self.duration
            } else {
                pos.min(self.duration)
            }
        } else {
            pos
        }
    }

    fn publish_status(&self) {
        let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        s.state = self.state;
        s.file = self.file.clone();
        s.position = self.current_position();
        s.duration = self.duration;
        s.problem = self.problem.clone();
    }
}

/// Checks an audio file path for the player. `null` = unload.
pub fn check_file(v: &Value) -> Result<Option<PathBuf>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.len() <= 1000 && !s.contains(char::is_control) && Path::new(s).is_absolute() => {
            Ok(Some(s.into()))
        }
        _ => Err(r"The file must be a full path, for example D:\Music\track.wav.".into()),
    }
}

/// Parses `"hh:mm:ss"`, `"mm:ss"`, or seconds into seconds.
pub fn parse_goto(v: &Value) -> Result<f64, String> {
    if let Some(n) = v.as_f64() {
        return (n.is_finite() && n >= 0.0)
            .then_some(n)
            .ok_or_else(|| "Time must be 0 or greater.".into());
    }
    let Some(s) = v.as_str() else {
        return Err("Use seconds or hh:mm:ss, for example 01:30.".into());
    };
    let parts: Vec<&str> = s.trim().split(':').collect();
    let bad = || "Use seconds or hh:mm:ss, for example 01:30.".to_string();
    match parts.as_slice() {
        [sec] => {
            let s: f64 = sec.parse().map_err(|_| bad())?;
            (s.is_finite() && s >= 0.0).then_some(s).ok_or_else(bad)
        }
        [min, sec] => {
            let m: u64 = min.parse().map_err(|_| bad())?;
            let s: f64 = sec.parse().map_err(|_| bad())?;
            (s.is_finite() && (0.0..60.0).contains(&s))
                .then_some(m as f64 * 60.0 + s)
                .ok_or_else(bad)
        }
        [hr, min, sec] => {
            let h: u64 = hr.parse().map_err(|_| bad())?;
            let m: u64 = min.parse().map_err(|_| bad())?;
            let s: f64 = sec.parse().map_err(|_| bad())?;
            (m < 60 && s.is_finite() && (0.0..60.0).contains(&s))
                .then_some(h as f64 * 3600.0 + m as f64 * 60.0 + s)
                .ok_or_else(bad)
        }
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_time_strings_and_numbers() {
        assert_eq!(parse_goto(&json!(12.5)).unwrap(), 12.5);
        assert_eq!(parse_goto(&json!("90")).unwrap(), 90.0);
        assert_eq!(parse_goto(&json!("01:30")).unwrap(), 90.0);
        assert_eq!(parse_goto(&json!("01:02:03.5")).unwrap(), 3723.5);
        assert!(parse_goto(&json!(-1)).is_err());
        assert!(parse_goto(&json!("01:60")).is_err());
        assert!(parse_goto(&json!("1:2:3:4")).is_err());
    }
}
