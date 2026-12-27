//! Records armed strips and buses: takes commands and runs the disk thread.

use crate::config::{FIRST_BUS, SLOTS};
use crate::core::lock;
use crate::graph::SlotEnd;
use crate::take::{Moment, Take, file_label};
use crate::tap::{Tap, TapControl, TapReader, tap};
use echoline_mixer::params::BUS_NAMES;
use echoline_mixer::{HARDWARE_STRIPS, P, State};
use echoline_record::{Container, Depth, Production, Spec};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long the disk may stand still without lost sound.
const BUFFER_SECONDS: usize = 10;
const BUFFER_BYTES: usize = 256 * 1024 * 1024;
/// How often the disk thread looks for new sound.
const WAKE: Duration = Duration::from_millis(50);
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

pub struct Recorder {
    /// Where the audio thread takes and returns its end of the buffer.
    graph: Arc<Mutex<SlotEnd<Tap>>>,
    /// Held during a whole start or stop, so that an ending recording cannot take the next one's tap.
    busy: Mutex<()>,
    session: Mutex<Option<Session>>,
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

fn spec(state: &State, rate: u32) -> Result<Spec, String> {
    let get = |p: P| state.get(p.id(&[])) as usize;
    Ok(Spec {
        container: [Container::Wav, Container::Bwf, Container::Aiff][get(P::RecFileType)],
        depth: match get(P::RecBits) {
            16 => Depth::Int16,
            24 => Depth::Int24,
            32 => Depth::Float32,
            n => return Err(format!("Files with {n} bits do not exist. Use 16, 24 or 32.")),
        },
        channels: get(P::RecChannels),
        rate,
        production: Production::default(),
    })
}

impl Recorder {
    pub fn new(graph: SlotEnd<Tap>) -> Self {
        Self {
            graph: Arc::new(Mutex::new(graph)),
            busy: Mutex::new(()),
            session: Mutex::new(None),
            status: Default::default(),
        }
    }

    /// Starts to record what is armed. The files exist when this returns.
    pub fn start(&self, state: &State, rate: u32, folder: &Path) -> Result<(), String> {
        let _busy = lock(&self.busy);
        if lock(&self.session).as_ref().is_some_and(|s| !s.thread.is_finished()) {
            return Err("A recording already runs.".into());
        }
        let (slots, names) = armed(state);
        if slots.is_empty() {
            return Err("Nothing is armed. Choose what to record first.".into());
        }
        let spec = spec(state, rate)?;
        let mixed = state.get(P::RecMultiTrack.id(&[])) == 0.0;
        let take = Take::create(folder, &Moment::now(), &names, mixed, &spec)
            .map_err(|e| format!("Cannot create the files in {}: {e}", folder.display()))?;
        // A mono file needs left and right.
        let channels = spec.channels.max(2);
        let frames = (BUFFER_SECONDS * rate as usize).min(BUFFER_BYTES / (4 * channels * slots.len()));
        let (tap, reader) = tap(slots, channels, frames);
        let control = reader.control.clone();
        let stop = Arc::new(AtomicBool::new(false));
        *lock(&self.status) = Status {
            recording: true,
            files: take.files().to_vec(),
            ..Default::default()
        };
        let disk = Disk {
            take,
            reader,
            rate,
            lost: 0,
            stop: stop.clone(),
            graph: self.graph.clone(),
            status: self.status.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("Echoline recorder".into())
            .spawn(move || disk.run());
        let thread = match thread {
            Ok(t) => t,
            Err(e) => {
                *lock(&self.status) = Status::default();
                return Err(format!("Cannot start the recorder: {e}"));
            }
        };
        let sent = lock(&self.graph).send(Some(tap));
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
        let _ = self.stop();
    }
}

/// The disk thread.
struct Disk {
    take: Take,
    reader: TapReader,
    /// Sample rate of the last block and of the files.
    rate: u32,
    /// Lost frames that are already in the files as silence.
    lost: u64,
    stop: Arc<AtomicBool>,
    graph: Arc<Mutex<SlotEnd<Tap>>>,
    status: Arc<Mutex<Status>>,
}

impl Disk {
    fn run(mut self) {
        let file_rate = f64::from(self.rate);
        let result = self.record(file_rate);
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

    fn record(&mut self, file_rate: f64) -> io::Result<()> {
        let mut saved = Instant::now();
        let mut stopping: Option<Instant> = None;
        loop {
            // First the question, then the sound: nothing can come in between.
            let ended = self.reader.ended();
            self.drain()?;
            {
                let mut s = lock(&self.status);
                s.seconds = self.take.frames() as f64 / file_rate;
                s.lost = self.reader.control.lost.load(Relaxed);
                if s.files.len() != self.take.files().len() {
                    s.files = self.take.files().to_vec();
                }
            }
            if ended || stopping.is_some_and(|t| t.elapsed() > GOODBYE) {
                let lost = self.reader.control.lost.load(Relaxed) - self.lost;
                return self.take.silence(lost, self.rate);
            }
            if stopping.is_none() && self.stop.load(Acquire) {
                stopping = Some(Instant::now());
                lock(&self.graph).send(None);
            }
            if stopping.is_some() {
                // The tap comes back with the audio thread's next block.
                lock(&self.graph).collect();
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            if saved.elapsed() > SAVE {
                self.take.save()?;
                saved = Instant::now();
            }
            std::thread::park_timeout(WAKE);
        }
    }

    fn drain(&mut self) -> io::Result<()> {
        let mut blocks = vec![vec![]; self.reader.tracks()];
        while let Some(b) = self.reader.next(&mut blocks) {
            if b.lost_before > 0 {
                self.take.silence(b.lost_before, self.rate)?;
                self.lost += b.lost_before;
            }
            self.rate = b.rate;
            self.take.write(&mut blocks, b.rate)?;
            blocks.iter_mut().for_each(Vec::clear);
        }
        Ok(())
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
        let (graph, _, end) = Graph::new(mixer);
        (Recorder::new(end), graph, c.state().clone(), folder)
    }

    #[test]
    fn a_hanging_audio_thread_does_not_keep_the_files_open() {
        let (r, mut graph, state, folder) = new("hang");
        r.start(&state, 48000, &folder).unwrap();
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
        r.start(&state, 48000, &folder).unwrap();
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
    fn a_write_error_ends_the_recording_and_says_why() {
        let (r, mut graph, state, folder) = new("error");
        let (tap, reader) = tap(vec![FIRST_BUS], 2, 48000);
        let mut take = Take::create(
            &folder,
            &Moment::now(),
            &["a".into()],
            false,
            &spec(&state, 48000).unwrap(),
        )
        .unwrap();
        // The next file cannot be created, because its folder is gone. A full disk fails the same way.
        take.limit = 1000;
        take.break_folder();
        let first = take.files()[0].clone();
        assert!(lock(&r.graph).send(Some(tap)));
        let disk = Disk {
            take,
            reader,
            rate: 48000,
            lost: 0,
            stop: Default::default(),
            graph: r.graph.clone(),
            status: r.status.clone(),
        };
        let thread = std::thread::spawn(move || disk.run());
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
}
