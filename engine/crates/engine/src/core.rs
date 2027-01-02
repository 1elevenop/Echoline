//! The running engine: threads, devices and settings.

use crate::asio::AsioController;
use crate::config::{CrashMarker, DeviceChoice, FIRST_BUS, SLOTS, Saved, SettingsFile, VbanSaved, slot_name};
use crate::graph::{Graph, GraphEnds, VBAN_STREAMS};
use crate::player::Player;
use crate::recorder::{Recorder, default_folder};
use crate::vban::Vban;
use echoline_dsp::Frame;
use echoline_io::link::LinkStats;
use echoline_io::time::now;
use echoline_mixer::{Controller, Mixer, P, create};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

/// The internal clock when no device is chosen for A1.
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
    pub asio: AsioController,
    pub marker: CrashMarker,
}

/// A thread that panicked must not take the engine's settings with it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub(crate) fn new(saved: Saved, problem: Option<String>, marker: CrashMarker) -> (Arc<Self>, Mixer) {
        let (controller, mixer) = create(saved.state, INTERNAL_RATE as f32);
        let mut choices = saved.devices.into_iter();
        let shared = Arc::new(Self {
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
            problem: Mutex::new(problem),
            asio: AsioController::default(),
            marker,
        });
        (shared, mixer)
    }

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
            vban: VbanSaved::default(),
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
        #[cfg(windows)]
        if let Some(v) = &mut graph.virtual_io {
            v.configure(block, rate);
        }
        self.internal_clock.store(internal, Relaxed);
        let (old_rate, old_block) = (self.rate.swap(rate, Relaxed), self.block.swap(block as u32, Relaxed));
        if (old_rate, old_block) != (rate, block as u32) {
            self.epoch.fetch_add(1, Release);
        }
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    file: Arc<SettingsFile>,
    #[cfg(windows)]
    virtual_ports: Option<crate::virtual_io::Ports>,
    recorder: Recorder,
    player: Player,
    vban: Vban,
    record_folder: Mutex<Option<PathBuf>>,
    record_prefix: Mutex<Option<String>>,
    vban_saved: Mutex<VbanSaved>,
    threads: Vec<JoinHandle<()>>,
    /// The threads to wake when a device choice changes, by slot.
    wake: Vec<Thread>,
}

impl Engine {
    /// Starts with the settings in `folder`. The text is a warning about a damaged file.
    pub fn start(folder: &Path) -> io::Result<(Self, Option<String>)> {
        let file = Arc::new(SettingsFile::new(folder));
        let marker = CrashMarker::new(folder);
        let (mut saved, mut warning) = file.load();
        let mut cleared_crash = false;
        if let Some(crashed) = marker.read() {
            marker.clear();
            if saved.devices[FIRST_BUS]
                .as_ref()
                .is_some_and(|d| d.asio && d.id == crashed)
            {
                saved.devices[FIRST_BUS] = None;
                cleared_crash = true;
                let msg = format!(
                    "ASIO driver '{crashed}' stopped unexpectedly last time and was turned off. Choose it again to retry."
                );
                warning = Some(match warning {
                    Some(w) => format!("{w} {msg}"),
                    None => msg,
                });
            }
        }
        let record_folder = Mutex::new(saved.record_folder.take());
        let record_prefix = Mutex::new(saved.record_prefix.take());
        let vban_saved = Mutex::new(std::mem::take(&mut saved.vban));
        let (shared, mixer) = Shared::new(saved, warning.clone(), marker);
        if cleared_crash {
            shared.dirty.store(true, Release);
        }
        let (graph, mut ends, recorder_end, player_end) = Graph::new(mixer);
        let vban = Vban::new(std::mem::take(&mut ends.vban_in), std::mem::take(&mut ends.vban_out));
        #[cfg(windows)]
        let (graph, virtual_ports) = {
            let mut graph = graph;
            match crate::virtual_io::Virtual::new() {
                Ok(v) => {
                    let ports = v.ports();
                    graph.virtual_io = Some(v);
                    (graph, Some(ports))
                }
                Err(e) => {
                    *lock(&shared.problem) = Some(format!("Virtual ASIO unavailable: {e}"));
                    (graph, None)
                }
            }
        };
        let mut e = Self {
            #[cfg(windows)]
            virtual_ports,
            shared,
            file,
            recorder: Recorder::new(recorder_end),
            player: Player::new(player_end, INTERNAL_RATE),
            vban,
            record_folder,
            record_prefix,
            vban_saved,
            threads: vec![],
            wake: vec![],
        };
        e.start_devices(graph, ends)?;
        e.sync_prerecord();
        e.sync_player();
        e.sync_vban();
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
        if slot == FIRST_BUS {
            *lock(&self.shared.problem) = None;
        }
        let s = &self.shared.slots[slot];
        *lock(&s.choice) = choice;
        s.generation.fetch_add(1, Release);
        self.shared.touch();
        self.wake[slot].unpark();
    }

    /// Reopen the selected audio endpoints while keeping the current mix.
    pub fn restart_audio(&self) {
        for (index, slot) in self.shared.slots.iter().enumerate() {
            if lock(&slot.choice).is_some() {
                slot.generation.fetch_add(1, Release);
                self.wake[index].unpark();
            }
        }
        self.shared.touch();
    }

    pub fn asio_control_panel(&self) -> Result<(), String> {
        if self.shared.asio.control_panel() {
            Ok(())
        } else {
            Err("No ASIO device is running on Bus[0].".into())
        }
    }

    /// Replaces the mixer settings and the devices.
    pub fn load(&self, saved: Saved) -> Result<(), String> {
        self.shared
            .control()
            .load(&saved.state.to_json())
            .map_err(|e| e.to_string())?;
        *lock(&self.record_folder) = saved.record_folder;
        *lock(&self.record_prefix) = saved.record_prefix;
        *lock(&self.vban_saved) = saved.vban;
        for (slot, d) in saved.devices.into_iter().enumerate() {
            if *lock(&self.shared.slots[slot].choice) != d {
                self.choose(slot, d);
            }
        }
        self.sync_vban();
        self.shared.touch();
        Ok(())
    }

    pub fn saved(&self) -> Saved {
        Saved {
            record_folder: lock(&self.record_folder).clone(),
            record_prefix: lock(&self.record_prefix).clone(),
            vban: lock(&self.vban_saved).clone(),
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

    pub(crate) fn network(&self) -> &Vban {
        &self.vban
    }

    pub fn sync_vban(&self) {
        let state = self.shared.control().state().clone();
        let names = lock(&self.vban_saved).clone();
        self.vban.sync(
            &state,
            &names,
            self.shared.rate.load(Relaxed),
            self.shared.block.load(Relaxed) as usize,
        );
    }

    pub fn set_vban_endpoint(
        &self,
        outgoing: bool,
        index: usize,
        name: Option<String>,
        ip: Option<String>,
    ) -> Result<(), String> {
        if index >= VBAN_STREAMS {
            return Err(format!("VBAN stream index {index} is out of range (0..7)."));
        }
        {
            let mut saved = lock(&self.vban_saved);
            let slot = if outgoing {
                &mut saved.outstreams[index]
            } else {
                &mut saved.instreams[index]
            };
            if let Some(n) = name {
                slot.name = n;
            }
            if let Some(addr) = ip {
                slot.ip = addr;
            }
        }
        self.sync_vban();
        self.shared.touch();
        Ok(())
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
                    "asio": choice.asio,
                    "asioRate": choice.rate,
                    "asioFrames": choice.frames,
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
        #[cfg(windows)]
        let clients = self
            .virtual_ports
            .as_ref()
            .map(crate::virtual_io::status)
            .unwrap_or(json!([]));
        #[cfg(not(windows))]
        let clients = json!([]);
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
            "virtualAsio":clients,
            "recorder": recorder,
            "player": self.player.status(),
            "vban": self.vban.status(),
        })
    }

    /// Does the slow work until somebody asks the engine to stop: sends settings that wait,
    /// saves about a second after a change, and calls `each` 50 times a second.
    pub fn housekeeping(&self, mut each: impl FnMut(&Shared)) {
        #[cfg(windows)]
        let mut previous = [(0, 0); echoline_asio_link::SLOTS];
        let mut last_save = Instant::now();
        while !self.shared.stopping() {
            std::thread::sleep(Duration::from_millis(20));
            #[cfg(windows)]
            if let Some(p) = &self.virtual_ports {
                crate::virtual_io::reap(p, &mut previous);
            }
            self.shared.control().flush();
            self.sync_prerecord();
            self.sync_player();
            self.sync_vban();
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
        self.vban.close();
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
/// While A1's chosen device is away, its last rate and block stay, so that the other devices keep
/// their links and nothing restarts twice.
pub fn run_internal_clock(s: &Shared, graph: &mut Graph, generation: u32, limit: Option<Duration>) {
    let (rate, block) = if lock(&s.slots[FIRST_BUS].choice).is_some() {
        (s.rate.load(Relaxed), s.block.load(Relaxed) as usize)
    } else {
        (INTERNAL_RATE, INTERNAL_BLOCK)
    };
    s.set_clock(graph, rate, block, true);
    let rate = f64::from(rate);
    let step = block as f64 / rate;
    let mut out: Vec<Frame> = vec![[0.0; 8]; block];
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

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_mixer::State;

    fn saved(a1: Option<&str>) -> Saved {
        let mut devices: [Option<DeviceChoice>; SLOTS] = std::array::from_fn(|_| None);
        devices[FIRST_BUS] = a1.map(|id| DeviceChoice {
            id: id.into(),
            exclusive: false,
            period_ms: None,
            ..Default::default()
        });
        Saved {
            state: State::default(),
            devices,
            record_folder: None,
            record_prefix: None,
            vban: Default::default(),
        }
    }

    fn clock(s: &Shared) -> (u32, u32, bool) {
        (
            s.rate.load(Relaxed),
            s.block.load(Relaxed),
            s.internal_clock.load(Relaxed),
        )
    }

    #[test]
    fn a1_that_fails_leaves_its_rate_and_block_so_nothing_restarts() {
        let (s, mixer) = Shared::new(saved(Some("x")), None, CrashMarker::none());
        let (mut graph, _ends, _recorder, _player) = Graph::new(mixer);
        s.set_clock(&mut graph, 44100, 1323, false);
        assert_eq!(clock(&s), (44100, 1323, false));
        let epoch = s.epoch.load(Acquire);
        let before = s.control().meters().frames();
        run_internal_clock(&s, &mut graph, 0, Some(Duration::from_millis(300)));
        assert_eq!(clock(&s), (44100, 1323, true));
        assert_eq!(s.epoch.load(Acquire), epoch);
        let frames = s.control().meters().frames() - before;
        assert!((4_000..20_000).contains(&frames), "{frames} frames in 0.3 s");
    }

    #[test]
    fn without_a_choice_for_a1_the_clock_is_the_normal_one() {
        let (s, mixer) = Shared::new(saved(None), None, CrashMarker::none());
        let (mut graph, _ends, _recorder, _player) = Graph::new(mixer);
        s.set_clock(&mut graph, 44100, 1323, false);
        run_internal_clock(&s, &mut graph, 0, Some(Duration::from_millis(20)));
        assert_eq!(clock(&s), (INTERNAL_RATE, INTERNAL_BLOCK as u32, true));
    }

    #[test]
    fn crashed_asio_marker_disables_asio_on_next_start_and_clears_after() {
        let dir = std::env::temp_dir().join(format!("echoline-asio-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = SettingsFile::new(&dir);
        let mut s = Saved::default();
        s.devices[FIRST_BUS] = Some(DeviceChoice {
            id: "{dead-asio}".into(),
            asio: true,
            ..Default::default()
        });
        file.save(&s).unwrap();
        CrashMarker::new(&dir).mark("{dead-asio}").unwrap();

        let (engine, warning) = Engine::start(&dir).unwrap();
        assert!(warning.unwrap().contains("{dead-asio}"));
        assert_eq!(engine.status()["clock"], "internal");
        assert!(engine.status()["devices"].as_array().unwrap().is_empty());
        assert_eq!(CrashMarker::new(&dir).read(), None);
        drop(engine);

        // Next start stays clean and does not warn again.
        let (engine2, warning2) = Engine::start(&dir).unwrap();
        assert_eq!(warning2, None);
        assert!(engine2.status()["devices"].as_array().unwrap().is_empty());
        drop(engine2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
