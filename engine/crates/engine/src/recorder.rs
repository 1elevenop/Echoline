//! Records armed strips and buses: takes commands and runs the disk thread.

use crate::config::{FIRST_BUS, SLOTS};
use crate::core::lock;
use crate::graph::SlotEnd;
use crate::take::{Moment, Take, Target, file_label};
use crate::tap::{Tap, TapControl, TapReader, tap};
use echoline_dsp::Frame;
use echoline_mixer::params::BUS_NAMES;
use echoline_mixer::{HARDWARE_STRIPS, P, State};
use echoline_record::{Container, Depth, Production, Spec};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long the disk may stand still without lost sound.
const BUFFER_SECONDS: usize = 10;
const BUFFER_BYTES: usize = 256 * 1024 * 1024;
/// How often the disk thread looks for new sound.
const WAKE: Duration = Duration::from_millis(50);
const WAKE_AT_END: Duration = Duration::from_millis(2);
/// Longest time to write without a look at commands and at the clock for the next save.
const PASS: Duration = Duration::from_millis(100);
/// How often the files are made safe against a crash.
const SAVE: Duration = Duration::from_secs(1);
/// How long to wait for the audio thread at the end. A device that hangs must not keep the
/// files open.
const GOODBYE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Status {
    recording: bool,
    seconds: f64,
    lost: u64,
    files: Vec<PathBuf>,
    /// Why the last recording failed.
    problem: Option<String>,
}

struct Session {
    stop: Arc<AtomicBool>,
    tap: Arc<TapControl>,
    thread: JoinHandle<()>,
}

#[derive(Clone, PartialEq, Eq)]
struct PreConfig {
    slots: Vec<usize>,
    channels: usize,
    seconds: usize,
    rate: u32,
}

struct Chunk {
    tracks: Vec<Vec<Frame>>,
    frames: usize,
    rate: u32,
    lost_before: u64,
}

struct PreRollResult {
    reader: TapReader,
    chunks: VecDeque<Chunk>,
    frames: usize,
}

struct PreRoll {
    config: PreConfig,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<PreRollResult>,
}

impl PreRoll {
    fn join(self) -> Option<PreRollResult> {
        self.stop.store(true, Release);
        self.thread.thread().unpark();
        self.thread.join().ok()
    }
}

pub struct Recorder {
    /// Where the audio thread takes and returns its end of the buffer.
    graph: Arc<Mutex<SlotEnd<Tap>>>,
    /// Held during a whole start, stop or sync, so that an ending recording cannot take the next one's tap.
    busy: Mutex<()>,
    session: Mutex<Option<Session>>,
    preroll: Mutex<Option<PreRoll>>,
    status: Arc<Mutex<Status>>,
}

/// The armed slots and their names for files.
fn armed(state: &State) -> (Vec<usize>, Vec<String>) {
    (0..SLOTS)
        .filter_map(|slot| {
            let (p, i) = if slot < FIRST_BUS {
                (P::RecArmStrip, slot)
            } else {
                (P::RecArmBus, slot - FIRST_BUS)
            };
            if state.get(p.id(&[i])) == 0.0 {
                return None;
            }
            // The names that the app shows.
            let (label, name) = if slot >= FIRST_BUS {
                (&state.bus_labels[i], BUS_NAMES[i].to_string())
            } else if i < HARDWARE_STRIPS {
                (&state.strip_labels[i], format!("Input {}", i + 1))
            } else {
                (&state.strip_labels[i], format!("Apps {}", i + 1 - HARDWARE_STRIPS))
            };
            let label = file_label(label);
            Some((slot, if label.is_empty() { name } else { label }))
        })
        .unzip()
}

fn spec(state: &State, rate: u32) -> Result<Target, String> {
    let get = |p: P| state.get(p.id(&[])) as usize;
    let channels = get(P::RecChannels);
    let file_type = get(P::RecFileType);
    if file_type == 3 {
        if channels > 2 {
            return Err("MP3 supports 1 or 2 channels (mono or stereo).".into());
        }
        let file_rate = match get(P::RecRate) {
            0 => match rate {
                44100 | 88200 | 176400 => 44100,
                _ => 48000,
            },
            r @ (44100 | 48000) => r as u32,
            88200 | 96000 | 176400 | 192000 => return Err("MP3 supports 44100 or 48000 Hz.".into()),
            r => {
                return Err(format!(
                    "Sample rate {r} Hz is not supported. Use 0, 44100, 48000, 88200, 96000, 176400 or 192000."
                ));
            }
        };
        return Ok(Target::Mp3 {
            rate: file_rate,
            channels,
            kbps: get(P::RecKbps) as u32,
        });
    }
    let file_rate = match get(P::RecRate) {
        0 => rate,
        r @ (44100 | 48000 | 88200 | 96000 | 176400 | 192000) => r as u32,
        r => {
            return Err(format!(
                "Sample rate {r} Hz is not supported. Use 0, 44100, 48000, 88200, 96000, 176400 or 192000."
            ));
        }
    };
    Ok(Target::Pcm(Spec {
        container: [Container::Wav, Container::Bwf, Container::Aiff][file_type],
        depth: match get(P::RecBits) {
            16 => Depth::Int16,
            24 => Depth::Int24,
            32 => Depth::Float32,
            n => return Err(format!("Files with {n} bits do not exist. Use 16, 24 or 32.")),
        },
        channels,
        rate: file_rate,
        production: Production::default(),
    }))
}

impl Recorder {
    pub fn new(graph: SlotEnd<Tap>) -> Self {
        Self {
            graph: Arc::new(Mutex::new(graph)),
            busy: Mutex::new(()),
            session: Mutex::new(None),
            preroll: Mutex::new(None),
            status: Default::default(),
        }
    }

    /// Starts or stops the background pre-record buffer when idle.
    pub fn sync(&self, state: &State, rate: u32) {
        let _busy = lock(&self.busy);
        if lock(&self.session).as_ref().is_some_and(|s| !s.thread.is_finished()) {
            return;
        }
        let seconds = state.get(P::RecPreRecord.id(&[])) as usize;
        let (slots, _) = if seconds > 0 { armed(state) } else { (vec![], vec![]) };
        let channels = (state.get(P::RecChannels.id(&[])) as usize).max(2);
        let want = (!slots.is_empty()).then_some(PreConfig {
            slots,
            channels,
            seconds,
            rate,
        });
        if lock(&self.preroll).as_ref().map(|p| &p.config) == want.as_ref() {
            return;
        }
        if let Some(old) = lock(&self.preroll).take() {
            drop(old.join());
        }
        let Some(cfg) = want else {
            lock(&self.graph).send(None);
            lock(&self.graph).collect();
            return;
        };
        let tap_frames = (BUFFER_SECONDS * cfg.rate as usize).min(BUFFER_BYTES / (4 * cfg.channels * cfg.slots.len()));
        let max_frames = (cfg.seconds * cfg.rate as usize).min(BUFFER_BYTES / (4 * cfg.channels * cfg.slots.len()));
        let (tap, reader) = tap(cfg.slots.clone(), cfg.channels, tap_frames);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let Ok(thread) = std::thread::Builder::new()
            .name("Echoline pre-record".into())
            .spawn(move || run_preroll(reader, max_frames, stop_flag))
        else {
            return;
        };
        if lock(&self.graph).send(Some(tap)) {
            *lock(&self.preroll) = Some(PreRoll {
                config: cfg,
                stop,
                thread,
            });
        } else {
            let _ = PreRoll {
                config: cfg,
                stop,
                thread,
            }
            .join();
        }
    }

    /// Starts to record what is armed. The files exist when this returns.
    pub fn start(&self, state: &State, rate: u32, folder: &Path, prefix: Option<&str>) -> Result<(), String> {
        let _busy = lock(&self.busy);
        if lock(&self.session).as_ref().is_some_and(|s| !s.thread.is_finished()) {
            return Err("A recording already runs.".into());
        }
        let _ = self.end();
        let (slots, names) = armed(state);
        if slots.is_empty() {
            return Err("Nothing is armed. Choose what to record first.".into());
        }
        let target = spec(state, rate)?;
        let mixed = state.get(P::RecMultiTrack.id(&[])) == 0.0;
        let stop_after = state.get(P::RecStopAfter.id(&[])) as u64;
        let pre_seconds = state.get(P::RecPreRecord.id(&[])) as usize;
        // A mono file needs left and right.
        let channels = target.channels().max(2);

        let mut pre = VecDeque::new();
        let mut promoted = None;
        if let Some(pr) = lock(&self.preroll).take() {
            let same_tap = pre_seconds > 0 && pr.config.slots == slots && pr.config.channels == channels;
            if let Some(res) = pr.join().filter(|_| same_tap) {
                let pre_secs = (res.frames / rate.max(1) as usize) as u32;
                pre = res.chunks;
                promoted = Some((Moment::now().shift_back(pre_secs), res.reader));
            }
        }

        let (moment, reader, pending_tap) = match promoted {
            Some((moment, reader)) => (moment, reader, None),
            None => {
                let frames = (BUFFER_SECONDS * rate as usize).min(BUFFER_BYTES / (4 * channels * slots.len()));
                let (tap, reader) = tap(slots, channels, frames);
                (Moment::now(), reader, Some(tap))
            }
        };

        let control = reader.control.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let plan = TakePlan {
            folder: folder.into(),
            prefix: prefix.map(str::to_string),
            moment,
            names,
            mixed,
            target,
            stop_after,
        };
        let graph = self.graph.clone();
        let status = self.status.clone();
        let stop_flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("Echoline recorder".into())
            .spawn(move || Disk::start_and_run(plan, reader, pre, rate, stop_flag, graph, status, ready_tx));
        let thread = match thread {
            Ok(t) => t,
            Err(e) => {
                if pending_tap.is_none() {
                    lock(&self.graph).send(None);
                    lock(&self.graph).collect();
                }
                *lock(&self.status) = Status::default();
                return Err(format!("Cannot start the recorder: {e}"));
            }
        };
        match ready_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                if pending_tap.is_none() {
                    lock(&self.graph).send(None);
                    lock(&self.graph).collect();
                }
                let _ = thread.join();
                return Err(e);
            }
            Err(_) => {
                if pending_tap.is_none() {
                    lock(&self.graph).send(None);
                    lock(&self.graph).collect();
                }
                let _ = thread.join();
                return Err("Cannot start the recorder.".into());
            }
        }
        let sent = match pending_tap {
            Some(tap) => lock(&self.graph).send(Some(tap)),
            None => true,
        };
        *lock(&self.session) = Some(Session {
            stop,
            tap: control,
            thread,
        });
        if sent {
            return Ok(());
        }
        self.end()?;
        Err("The mixer does not run, so nothing was recorded.".into())
    }

    /// Ends the recording and waits until the files are complete.
    pub fn stop(&self) -> Result<(), String> {
        let _busy = lock(&self.busy);
        self.end()
    }

    /// Ends any recording and pre-record buffer on engine shutdown.
    pub fn close(&self) {
        let _busy = lock(&self.busy);
        let _ = self.end();
        if let Some(pr) = lock(&self.preroll).take() {
            drop(pr.join());
            lock(&self.graph).send(None);
            lock(&self.graph).collect();
        }
    }

    fn end(&self) -> Result<(), String> {
        let Some(s) = lock(&self.session).take() else {
            return Ok(());
        };
        s.stop.store(true, Release);
        s.thread.thread().unpark();
        s.thread
            .join()
            .map_err(|_| "The recorder failed. The files are complete up to the last second.".to_string())?;
        lock(&self.status).problem.clone().map_or(Ok(()), Err)
    }

    pub fn pause(&self, on: bool) -> Result<(), String> {
        match &*lock(&self.session) {
            Some(s) if !s.thread.is_finished() => {
                s.tap.paused.store(on, Release);
                Ok(())
            }
            _ => Err("No recording runs.".into()),
        }
    }

    pub fn status(&self) -> Value {
        // Nobody holds these locks while waiting for the disk.
        let paused = lock(&self.session).as_ref().is_some_and(|s| s.tap.paused.load(Acquire));
        let s = lock(&self.status);
        json!({
            "state": match (s.recording, paused) {
                (false, _) => "stopped",
                (true, true) => "paused",
                (true, false) => "recording",
            },
            "seconds": (s.seconds * 10.0).floor() / 10.0,
            "lost": s.lost,
            "files": s.files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>(),
            "problem": s.problem,
        })
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.close();
    }
}

fn run_preroll(mut reader: TapReader, max_frames: usize, stop: Arc<AtomicBool>) -> PreRollResult {
    let mut chunks: VecDeque<Chunk> = VecDeque::new();
    let mut total_frames = 0usize;
    let mut scratch = vec![vec![]; reader.tracks()];
    while !stop.load(Acquire) {
        while let Some(b) = reader.next(&mut scratch) {
            let frames = b.frames;
            if frames > 0 || b.lost_before > 0 {
                let tracks = std::mem::replace(&mut scratch, vec![vec![]; reader.tracks()]);
                chunks.push_back(Chunk {
                    tracks,
                    frames,
                    rate: b.rate,
                    lost_before: b.lost_before,
                });
                total_frames += frames;
            }
            while total_frames > max_frames {
                let Some(front) = chunks.front_mut() else { break };
                let excess = total_frames - max_frames;
                if excess >= front.frames {
                    total_frames -= front.frames;
                    chunks.pop_front();
                } else {
                    for t in &mut front.tracks {
                        t.drain(..excess);
                    }
                    front.frames -= excess;
                    front.lost_before = 0;
                    total_frames -= excess;
                }
            }
        }
        if !stop.load(Acquire) {
            std::thread::park_timeout(WAKE);
        }
    }
    PreRollResult {
        reader,
        chunks,
        frames: total_frames,
    }
}

struct TakePlan {
    folder: PathBuf,
    prefix: Option<String>,
    moment: Moment,
    names: Vec<String>,
    mixed: bool,
    target: Target,
    stop_after: u64,
}

/// The disk thread.
struct Disk {
    take: Take,
    reader: TapReader,
    pre: VecDeque<Chunk>,
    /// Sample rate of the last incoming block.
    rate: u32,
    /// Lost frames that are already in the files as silence.
    lost: u64,
    stop: Arc<AtomicBool>,
    graph: Arc<Mutex<SlotEnd<Tap>>>,
    status: Arc<Mutex<Status>>,
}

impl Disk {
    #[allow(clippy::too_many_arguments)]
    fn start_and_run(
        plan: TakePlan,
        reader: TapReader,
        pre: VecDeque<Chunk>,
        rate: u32,
        stop: Arc<AtomicBool>,
        graph: Arc<Mutex<SlotEnd<Tap>>>,
        status: Arc<Mutex<Status>>,
        ready: mpsc::SyncSender<Result<(), String>>,
    ) {
        let mut take = match Take::create(
            &plan.folder,
            plan.prefix.as_deref(),
            &plan.moment,
            &plan.names,
            plan.mixed,
            &plan.target,
        ) {
            Ok(t) => t,
            Err(e) => {
                let _ = ready.send(Err(format!(
                    "Cannot create the files in {}: {e}",
                    plan.folder.display()
                )));
                return;
            }
        };
        take.set_stop_after(plan.stop_after);
        *lock(&status) = Status {
            recording: true,
            files: take.files().to_vec(),
            ..Default::default()
        };
        let _ = ready.send(Ok(()));
        Self {
            take,
            reader,
            pre,
            rate,
            lost: 0,
            stop,
            graph,
            status,
        }
        .run();
    }

    fn run(mut self) {
        let file_rate = f64::from(self.take.rate());
        let result = self.flush_pre().and_then(|()| self.record(file_rate));
        if !self.reader.ended() {
            // After an error, the audio thread still has the tap.
            lock(&self.graph).send(None);
            let start = Instant::now();
            while result.is_err() && !self.reader.ended() && start.elapsed() < GOODBYE {
                std::thread::sleep(Duration::from_millis(2));
                lock(&self.graph).collect();
            }
        }
        let Self { take, status, .. } = self;
        let seconds = take.frames() as f64 / file_rate;
        let result = result.and(take.finish());
        let mut s = lock(&status);
        s.recording = false;
        s.seconds = seconds;
        s.problem = result.err().map(|e| format!("The recording stopped: {e}"));
    }

    fn flush_pre(&mut self) -> io::Result<()> {
        while let Some(mut c) = self.pre.pop_front() {
            if c.lost_before > 0 {
                self.take.silence(c.lost_before, self.rate)?;
                self.lost += c.lost_before;
                if self.take.stopped() {
                    break;
                }
            }
            self.rate = c.rate;
            if !c.tracks[0].is_empty() {
                self.take.write(&mut c.tracks, c.rate)?;
                if self.take.stopped() {
                    break;
                }
            }
        }
        Ok(())
    }

    fn record(&mut self, file_rate: f64) -> io::Result<()> {
        let mut saved = Instant::now();
        let mut stopping: Option<Instant> = None;
        loop {
            // First the question, then the sound: nothing can come in between.
            let ended = self.reader.ended();
            let more = self.drain()?;
            {
                let mut s = lock(&self.status);
                s.seconds = self.take.frames() as f64 / file_rate;
                s.lost = self.reader.control.lost.load(Relaxed);
                if s.files.len() != self.take.files().len() {
                    s.files = self.take.files().to_vec();
                }
            }
            let done = self.take.stopped();
            if (done || !more) && (ended || stopping.is_some_and(|t| t.elapsed() > GOODBYE)) {
                if done {
                    return Ok(());
                }
                let lost = self.reader.control.lost.load(Relaxed) - self.lost;
                return self.take.silence(lost, self.rate);
            }
            if stopping.is_none() && (done || self.stop.load(Acquire)) {
                stopping = Some(Instant::now());
                lock(&self.graph).send(None);
            }
            if saved.elapsed() > SAVE {
                self.take.save()?;
                saved = Instant::now();
            }
            if stopping.is_some() {
                // The tap comes back with the audio thread's next block.
                lock(&self.graph).collect();
            }
            if !more {
                std::thread::park_timeout(if stopping.is_some() { WAKE_AT_END } else { WAKE });
            }
        }
    }

    /// Writes what is waiting, but not more than about [`PASS`]: on a disk that is too slow there
    /// is always more. True if some is left.
    fn drain(&mut self) -> io::Result<bool> {
        let mut blocks = vec![vec![]; self.reader.tracks()];
        let start = Instant::now();
        while !self.take.stopped() {
            let Some(b) = self.reader.next(&mut blocks) else {
                break;
            };
            if b.lost_before > 0 {
                self.take.silence(b.lost_before, self.rate)?;
                self.lost += b.lost_before;
                if self.take.stopped() {
                    break;
                }
            }
            self.rate = b.rate;
            self.take.write(&mut blocks, b.rate)?;
            blocks.iter_mut().for_each(Vec::clear);
            if start.elapsed() > PASS {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// `Music\Echoline` of the user.
pub fn default_folder() -> Option<PathBuf> {
    #[cfg(windows)]
    let music = {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{FOLDERID_Music, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
        // SAFETY: Windows gives us a text that ends with zero, and we free it once.
        unsafe {
            let p = SHGetKnownFolderPath(&FOLDERID_Music, KF_FLAG_DEFAULT, None).ok()?;
            let text = p.to_string();
            CoTaskMemFree(Some(p.as_ptr().cast()));
            PathBuf::from(text.ok()?)
        }
    };
    #[cfg(not(windows))]
    let music = std::env::temp_dir();
    Some(music.join("Echoline"))
}

/// Checks the folder of a request or settings file. `null` = the default folder.
pub fn check_folder(v: &Value) -> Result<Option<PathBuf>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.len() <= 1000 && !s.contains(char::is_control) && Path::new(s).is_absolute() => {
            Ok(Some(s.into()))
        }
        _ => Err(r"The folder must be a full path, for example D:\Recordings.".into()),
    }
}

/// Checks the prefix of a request or settings file. `null` or empty = none.
pub fn check_prefix(v: &Value) -> Result<Option<String>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if !s.contains(char::is_control) => {
            if s.trim().is_empty() {
                return Ok(None);
            }
            let clean = file_label(s);
            if clean.is_empty() {
                return Err("The prefix has no characters allowed in file names.".into());
            }
            if clean.chars().count() > 80 {
                return Err("The prefix is too long (at most 80 characters).".into());
            }
            Ok(Some(clean))
        }
        _ => Err("The prefix must be a text, or null for none.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Graph;
    use echoline_mixer::create;

    /// A recorder with A1 armed, its graph, and an empty folder.
    fn new(name: &str) -> (Recorder, Graph, State, PathBuf) {
        let folder = std::env::temp_dir().join(format!("echoline-disk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let (mut c, mixer) = create(State::default(), 48000.0);
        c.set_by_name("Recorder.ArmBus[0]", 1.0).unwrap();
        let (graph, _, end, _) = Graph::new(mixer);
        (Recorder::new(end), graph, c.state().clone(), folder)
    }

    #[test]
    fn a_hanging_audio_thread_does_not_keep_the_files_open() {
        let (r, mut graph, state, folder) = new("hang");
        r.start(&state, 48000, &folder, None).unwrap();
        graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
        // From here on the graph does not run.
        let begin = Instant::now();
        r.stop().unwrap();
        assert!((GOODBYE..GOODBYE * 3).contains(&begin.elapsed()));
        assert_eq!(
            (&r.status()["state"], &r.status()["seconds"]),
            (&json!("stopped"), &json!(0.0))
        );
        let len = std::fs::metadata(&lock(&r.status).files[0]).unwrap().len();
        assert!(len > 480 * 6, "{len}");

        // When it runs again, so does the recorder.
        r.start(&state, 48000, &folder, None).unwrap();
        for _ in 0..20 {
            graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
        }
        std::thread::scope(|s| {
            let stop = s.spawn(|| r.stop());
            while !stop.is_finished() {
                graph.process(&mut [], 0.0, 48000.0);
                std::thread::sleep(Duration::from_millis(1));
            }
            stop.join().unwrap().unwrap();
        });
        assert_eq!(r.status()["seconds"], 0.2);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_disk_that_stays_too_slow_loses_sound_but_nothing_else() {
        let (r, mut graph, state, folder) = new("slow");
        let (tap, reader) = tap(vec![0, FIRST_BUS], 2, 4800);
        let target = spec(&state, 48000).unwrap();
        assert!(lock(&r.graph).send(Some(tap)));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(1);
        let disk_folder = folder.clone();
        let disk_stop = stop.clone();
        let disk_graph = r.graph.clone();
        let disk_status = r.status.clone();
        let thread = std::thread::spawn(move || {
            let names = ["a".into(), "b".into()];
            let mut take = Take::create(&disk_folder, None, &Moment::now(), &names, false, &target).unwrap();
            take.delay = Duration::from_millis(2);
            let _ = tx.send(take.files().to_vec());
            Disk {
                take,
                reader,
                pre: VecDeque::new(),
                rate: 48000,
                lost: 0,
                stop: disk_stop,
                graph: disk_graph,
                status: disk_status,
            }
            .run();
        });
        let files = rx.recv().unwrap();
        let length = |f: &PathBuf| {
            let b = std::fs::read(f).unwrap();
            let at = b.windows(4).position(|w| w == b"data").unwrap() + 4;
            u64::from(u32::from_le_bytes(b[at..at + 4].try_into().unwrap())) / 6
        };
        // The audio comes several times faster than the disk takes it.
        let begin = Instant::now();
        let (mut pushed, mut saved) = (0, 0);
        while !thread.is_finished() {
            assert!(begin.elapsed() < Duration::from_secs(10), "the recorder does not stop");
            if begin.elapsed() > SAVE + Duration::from_millis(500) && !stop.load(Acquire) {
                saved = length(&files[0]);
                assert!(r.status()["lost"].as_u64().unwrap() > 0);
                stop.store(true, Release);
            }
            graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
            pushed += 480;
            std::thread::sleep(Duration::from_micros(200));
        }
        thread.join().unwrap();
        assert!(saved > 0, "nothing was saved while the disk was behind");
        let s = r.status();
        assert_eq!((&s["state"], &s["problem"]), (&json!("stopped"), &Value::Null));
        assert_eq!(length(&files[0]), length(&files[1]));
        // Delivered and lost sound together are all of the time until the stop.
        assert!(length(&files[0]) > s["lost"].as_u64().unwrap() && length(&files[0]) <= pushed);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_write_error_ends_the_recording_and_says_why() {
        let (r, mut graph, state, folder) = new("error");
        let (tap, reader) = tap(vec![FIRST_BUS], 2, 48000);
        let target = spec(&state, 48000).unwrap();
        assert!(lock(&r.graph).send(Some(tap)));
        let (tx, rx) = mpsc::sync_channel(1);
        let disk_folder = folder.clone();
        let disk_graph = r.graph.clone();
        let disk_status = r.status.clone();
        let thread = std::thread::spawn(move || {
            let mut take = Take::create(&disk_folder, None, &Moment::now(), &["a".into()], false, &target).unwrap();
            // The next file cannot be created, because its folder is gone.
            take.limit = 1000;
            take.break_folder();
            let _ = tx.send(take.files()[0].clone());
            Disk {
                take,
                reader,
                pre: VecDeque::new(),
                rate: 48000,
                lost: 0,
                stop: Default::default(),
                graph: disk_graph,
                status: disk_status,
            }
            .run();
        });
        let first = rx.recv().unwrap();
        while !thread.is_finished() {
            graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
            std::thread::sleep(Duration::from_millis(1));
        }
        thread.join().unwrap();
        let s = r.status();
        assert_eq!(s["state"], "stopped");
        assert!(
            s["problem"].as_str().unwrap().starts_with("The recording stopped: "),
            "{s}"
        );
        // The first file has everything up to the error, and its header says so.
        let b = std::fs::read(&first).unwrap();
        let at = b.windows(4).position(|w| w == b"data").unwrap() + 4;
        assert_eq!(b[at..at + 4], 6000u32.to_le_bytes());
        assert_eq!(b.len(), at + 4 + 6000);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn prerecord_keeps_audio_from_before_start() {
        let (mut r, mut graph, mut state, folder) = new("preroll");
        state.set(P::RecPreRecord.id(&[]), 1.0, |_, _| {}).unwrap();
        r.sync(&state, 48000);
        for _ in 0..80 {
            graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
            std::thread::sleep(Duration::from_millis(2));
        }
        r.start(&state, 48000, &folder, Some("Pre")).unwrap();
        std::thread::scope(|s| {
            let stop = s.spawn(|| r.stop());
            while !stop.is_finished() {
                graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
                std::thread::sleep(Duration::from_millis(2));
            }
            stop.join().unwrap().unwrap();
        });
        let s = r.status();
        assert_eq!(s["state"], "stopped");
        let file = PathBuf::from(s["files"][0].as_str().unwrap());
        assert!(
            file.file_name().unwrap().to_str().unwrap().starts_with("Pre "),
            "{}",
            file.display()
        );
        // About 0.8 s before start plus a few blocks while stopping, capped at ~1 s pre-roll.
        let b = std::fs::read(&file).unwrap();
        let at = b.windows(4).position(|w| w == b"data").unwrap() + 4;
        let frames = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize / 6;
        assert!(frames >= 25_000, "expected pre-rolled frames, got {frames}");

        // Turning pre-record off detaches the tap when idle.
        state.set(P::RecPreRecord.id(&[]), 0.0, |_, _| {}).unwrap();
        r.sync(&state, 48000);
        graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
        assert!(lock(&r.preroll).is_none());
        let _ = &mut r;
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn stop_after_ends_the_recording_at_the_exact_frame() {
        let (r, mut graph, mut state, folder) = new("stopafter");
        state.set(P::RecStopAfter.id(&[]), 1.0, |_, _| {}).unwrap();
        r.start(&state, 48000, &folder, None).unwrap();
        let begin = Instant::now();
        while r.status()["state"] == "recording" {
            assert!(begin.elapsed() < Duration::from_secs(5), "stop timer did not fire");
            graph.process(&mut [[0.0; 8]; 480], 0.0, 48000.0);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(r.status()["seconds"], 1.0);
        r.stop().unwrap();
        let file = PathBuf::from(r.status()["files"][0].as_str().unwrap());
        let b = std::fs::read(&file).unwrap();
        let at = b.windows(4).position(|w| w == b"data").unwrap() + 4;
        let len = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(len, 48000 * 6);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
