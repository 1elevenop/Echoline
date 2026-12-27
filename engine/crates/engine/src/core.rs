//! The running engine: threads, devices and settings.

use crate::config::{DeviceChoice, FIRST_BUS, SLOTS, Saved, SettingsFile, slot_name};
use crate::graph::{Graph, GraphEnds};
use crate::player::Player;
use crate::recorder::{Recorder, default_folder};
use echoline_dsp::Frame;
use echoline_io::link::LinkStats;
use echoline_io::time::now;
use echoline_mixer::{Controller, P, create};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

/// Rate of the internal clock.
const INTERNAL_RATE: u32 = 48000;
const INTERNAL_BLOCK: usize = 480;

/// What a device thread reports.
#[derive(Default)]
pub struct SlotStatus {
    /// "off", "running", or why it does not run.
    pub text: String,
    pub rate: u32,
    pub latency_ms: f64,
    pub link: Option<Arc<LinkStats>>,
}

pub struct SlotShared {
    pub choice: Mutex<Option<DeviceChoice>>,
    /// Counts changes of `choice`.
    pub generation: AtomicU32,
    pub status: Mutex<SlotStatus>,
    /// Dropouts that the device itself reported.
    pub gaps: AtomicU64,
}

pub struct Shared {
    control: Mutex<Controller>,
    pub slots: [SlotShared; SLOTS],
    pub stop: AtomicBool,
    /// The mix's sample rate, and how many frames the clock asks for at once.
    pub rate: AtomicU32,
    pub block: AtomicU32,
    /// Counts changes of `rate` and `block`: the device threads then make new links.
    pub epoch: AtomicU32,
    pub internal_clock: AtomicBool,
    dirty: AtomicBool,
    /// Counts changes of settings, labels and devices, so that an app notices what others changed.
    changes: AtomicU64,
    problem: Mutex<Option<String>>,
}

/// A thread that panicked must not take the engine's settings with it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn control(&self) -> MutexGuard<'_, Controller> {
        lock(&self.control)
    }

    pub fn touch(&self) {
        self.changes.fetch_add(1, AcqRel);
        self.dirty.store(true, Release);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Acquire)
    }

    pub fn set_status(&self, slot: usize, text: &str) {
        let mut s = lock(&self.slots[slot].status);
        if s.text != text {
            *s = SlotStatus {
                text: text.into(),
                ..Default::default()
            };
        }
    }

    fn saved(&self) -> Saved {
        let state = self.control().state().clone();
        Saved {
            state,
            devices: std::array::from_fn(|i| lock(&self.slots[i].choice).clone()),
            record_folder: None, // `Engine::saved` knows it
            record_prefix: None,
        }
    }

    /// Prepares the graph for a clock. Allocates, so only while no audio runs.
    pub fn set_clock(&self, graph: &mut Graph, rate: u32, block: usize, internal: bool) {
        if self.rate.load(Relaxed) != rate {
            let mut c = self.control();
            let (new, mixer) = create(c.state().clone(), rate as f32);
            *c = new;
            graph.mixer = mixer;
        }
        self.internal_clock.store(internal, Relaxed);
        let same = self.rate.swap(rate, Relaxed) == rate && self.block.swap(block as u32, Relaxed) == block as u32;
        if !same {
            self.epoch.fetch_add(1, Release);
        }
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    file: Arc<SettingsFile>,
    recorder: Recorder,
    player: Player,
    record_folder: Mutex<Option<PathBuf>>,
    record_prefix: Mutex<Option<String>>,
    threads: Vec<JoinHandle<()>>,
    /// The threads to wake when a device choice changes, by slot.
    wake: Vec<Thread>,
}

impl Engine {
    /// Starts with the settings in `folder`. The text is a warning about a damaged file.
    pub fn start(folder: &Path) -> io::Result<(Self, Option<String>)> {
        let file = Arc::new(SettingsFile::new(folder));
        let (saved, warning) = file.load();
        let (controller, mixer) = create(saved.state, INTERNAL_RATE as f32);
        let mut choices = saved.devices.into_iter();
        let shared = Arc::new(Shared {
            control: Mutex::new(controller),
            slots: std::array::from_fn(|_| SlotShared {
                choice: Mutex::new(choices.next().flatten()),
                generation: AtomicU32::new(0),
                status: Mutex::new(SlotStatus {
                    text: "off".into(),
                    ..Default::default()
                }),
                gaps: AtomicU64::new(0),
            }),
            stop: AtomicBool::new(false),
            rate: AtomicU32::new(INTERNAL_RATE),
            block: AtomicU32::new(INTERNAL_BLOCK as u32),
            epoch: AtomicU32::new(0),
            internal_clock: AtomicBool::new(true),
            dirty: AtomicBool::new(false),
            changes: AtomicU64::new(0),
            problem: Mutex::new(warning.clone()),
        });
        let (graph, ends, recorder_end, player_end) = Graph::new(mixer);
        let mut e = Self {
            shared,
            file,
            recorder: Recorder::new(recorder_end),
            player: Player::new(player_end, INTERNAL_RATE),
            record_folder: Mutex::new(saved.record_folder),
            record_prefix: Mutex::new(saved.record_prefix),
            threads: vec![],
            wake: vec![],
        };
        e.start_devices(graph, ends)?;
        e.sync_prerecord();
        e.sync_player();
        Ok((e, warning))
    }

    fn spawn(&mut self, name: &str, f: impl FnOnce(Arc<Shared>) + Send + 'static) -> io::Result<Thread> {
        let shared = self.shared.clone();
        let t = std::thread::Builder::new()
            .name(format!("Echoline {name}"))
            .spawn(move || f(shared))?;
        let thread = t.thread().clone();
        self.threads.push(t);
        Ok(thread)
    }

    #[cfg(windows)]
    fn start_devices(&mut self, graph: Graph, ends: GraphEnds) -> io::Result<()> {
        use crate::devices;
        for (i, end) in ends.inputs.into_iter().enumerate() {
            let t = self.spawn(&slot_name(i), move |s| devices::input_thread(&s, i, end))?;
            self.wake.push(t);
        }
        let clock = self.spawn("clock", |s| devices::clock_thread(&s, graph))?;
        self.wake.push(clock);
        for (i, end) in ends.outputs.into_iter().enumerate().skip(1) {
            let slot = FIRST_BUS + i;
            let t = self.spawn(&slot_name(slot), move |s| devices::output_thread(&s, slot, end))?;
            self.wake.push(t);
        }
        Ok(())
    }

    /// Without WASAPI only the internal clock runs. This is for the tests on Linux.
    #[cfg(not(windows))]
    fn start_devices(&mut self, mut graph: Graph, ends: GraphEnds) -> io::Result<()> {
        let clock = self.spawn("clock", move |s| {
            let _ends = ends;
            echoline_io::time::flush_denormals();
            let mut generation = s.slots[FIRST_BUS].generation.load(Acquire);
            while !s.stopping() {
                run_internal_clock(&s, &mut graph, generation, None);
                generation = s.slots[FIRST_BUS].generation.load(Acquire);
            }
        })?;
        self.wake = vec![clock; SLOTS];
        Ok(())
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Chooses the device of a strip or bus. `None` = no device.
    pub fn choose(&self, slot: usize, choice: Option<DeviceChoice>) {
        let s = &self.shared.slots[slot];
        *lock(&s.choice) = choice;
        s.generation.fetch_add(1, Release);
        self.shared.touch();
        self.wake[slot].unpark();
    }

    /// Replaces the mixer settings and the devices.
    pub fn load(&self, saved: Saved) -> Result<(), String> {
        self.shared
            .control()
            .load(&saved.state.to_json())
            .map_err(|e| e.to_string())?;
        *lock(&self.record_folder) = saved.record_folder;
        *lock(&self.record_prefix) = saved.record_prefix;
        for (slot, d) in saved.devices.into_iter().enumerate() {
            if *lock(&self.shared.slots[slot].choice) != d {
                self.choose(slot, d);
            }
        }
        self.shared.touch();
        Ok(())
    }

    pub fn saved(&self) -> Saved {
        Saved {
            record_folder: lock(&self.record_folder).clone(),
            record_prefix: lock(&self.record_prefix).clone(),
            ..self.shared.saved()
        }
    }

    /// Records what is armed.
    pub fn start_recording(&self) -> Result<(), String> {
        let folder = self
            .recording_folder()
            .ok_or("Windows names no Music folder. Choose a folder for recordings.")?;
        let state = self.shared.control().state().clone();
        let prefix = lock(&self.record_prefix).clone();
        self.recorder
            .start(&state, self.shared.rate.load(Relaxed), &folder, prefix.as_deref())
    }

    pub fn sync_prerecord(&self) {
        let state = self.shared.control().state().clone();
        self.recorder.sync(&state, self.shared.rate.load(Relaxed));
    }

    pub fn sync_player(&self) {
        let c = self.shared.control();
        let s = c.state();
        self.player.sync(
            self.shared.rate.load(Relaxed),
            s.get(P::RecLoop.id(&[])) != 0.0,
            s.get(P::RecPlayOnLoad.id(&[])) != 0.0,
        );
    }

    pub fn player(&self) -> &Player {
        &self.player
    }

    pub fn recorder(&self) -> &Recorder {
        &self.recorder
    }

    fn recording_folder(&self) -> Option<PathBuf> {
        lock(&self.record_folder).clone().or_else(default_folder)
    }

    /// The folder for the next recordings; `None` = the default one.
    pub fn set_recording_folder(&self, folder: Option<PathBuf>) {
        *lock(&self.record_folder) = folder;
        self.shared.touch();
    }

    /// The prefix for the next recordings; `None` = no prefix.
    pub fn set_recording_prefix(&self, prefix: Option<String>) {
        *lock(&self.record_prefix) = prefix;
        self.shared.touch();
    }

    pub fn status(&self) -> Value {
        let s = &self.shared;
        let devices: Vec<Value> = (0..SLOTS)
            .filter_map(|i| {
                let choice = lock(&s.slots[i].choice).clone()?;
                let st = lock(&s.slots[i].status);
                let link = st.link.as_ref().map_or(0, |l| l.underruns.load(Relaxed));
                Some(json!({
                    "slot": slot_name(i),
                    "id": choice.id,
                    "exclusive": choice.exclusive,
                    "periodMs": choice.period_ms,
                    "state": st.text,
                    "rate": st.rate,
                    "latencyMs": (st.latency_ms * 10.0).round() / 10.0,
                    "dropouts": link + s.slots[i].gaps.load(Relaxed),
                }))
            })
            .collect();
        let labels: Value = {
            let c = s.control();
            let all = c.state().strip_labels.iter().chain(&c.state().bus_labels).enumerate();
            all.filter(|(_, l)| !l.is_empty())
                .map(|(i, l)| (slot_name(i), json!(l)))
                .collect()
        };
        let mut recorder = self.recorder.status();
        recorder["folder"] = json!(self.recording_folder().map(|f| f.to_string_lossy().into_owned()));
        recorder["prefix"] = json!(*lock(&self.record_prefix));
        json!({
            "changes": s.changes.load(Acquire),
            "labels": labels,
            "rate": s.rate.load(Relaxed),
            "block": s.block.load(Relaxed),
            "clock": if s.internal_clock.load(Relaxed) { "internal" } else { "device" },
            "frames": s.control().meters().frames(),
            "devices": devices,
            "problem": *lock(&s.problem),
            "recorder": recorder,
            "player": self.player.status(),
        })
    }

    /// Does the slow work until somebody asks the engine to stop: sends settings that wait,
    /// saves about a second after a change, and calls `each` 50 times a second.
    pub fn housekeeping(&self, mut each: impl FnMut(&Shared)) {
        let mut last_save = Instant::now();
        while !self.shared.stopping() {
            std::thread::sleep(Duration::from_millis(20));
            self.shared.control().flush();
            self.sync_prerecord();
            self.sync_player();
            each(&self.shared);
            if last_save.elapsed() > Duration::from_secs(1) {
                last_save = Instant::now();
                self.save_if_changed();
            }
        }
    }

    fn save_if_changed(&self) {
        if self.shared.dirty.swap(false, AcqRel) {
            let r = self.file.save(&self.saved());
            let text = r.as_ref().err().map(|e| format!("Cannot save the settings: {e}"));
            if text.is_some() {
                self.shared.dirty.store(true, Release); // try again
            }
            *lock(&self.shared.problem) = text;
        }
    }

    pub fn ask_to_stop(&self) {
        self.shared.stop.store(true, Release);
        self.wake.iter().for_each(Thread::unpark);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // While the clock still runs, so that nothing at the end is missing.
        self.recorder.close();
        self.player.close();
        self.ask_to_stop();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        self.save_if_changed();
    }
}

/// Runs the mix without a device until A1's choice changes, the engine stops, or `limit` is over.
pub fn run_internal_clock(s: &Shared, graph: &mut Graph, generation: u32, limit: Option<Duration>) {
    s.set_clock(graph, INTERNAL_RATE, INTERNAL_BLOCK, true);
    let rate = f64::from(INTERNAL_RATE);
    let step = INTERNAL_BLOCK as f64 / rate;
    let mut out: [Frame; INTERNAL_BLOCK] = [[0.0; 8]; INTERNAL_BLOCK];
    let start = now();
    let mut due = start;
    while !s.stopping() && s.slots[FIRST_BUS].generation.load(Acquire) == generation {
        if limit.is_some_and(|l| now() - start > l.as_secs_f64()) {
            return;
        }
        due += step;
        let wait = due - now();
        if wait > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(wait));
        } else if wait < -0.2 {
            due = now(); // the PC slept: do not run hundreds of blocks at once
        }
        graph.process(&mut out, due, rate);
    }
}
