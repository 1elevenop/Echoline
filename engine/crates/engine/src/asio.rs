//! ASIO A1 driver thread (single-threaded COM with a message loop) and supervision by the clock
//! thread.

use crate::config::FIRST_BUS;
use crate::core::{Shared, SlotStatus, lock, run_internal_clock};
use crate::graph::Graph;
use echoline_io::asio::session::{AsioError, Session};
use echoline_io::format::{ChannelIn, ChannelOut};
use std::collections::VecDeque;
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct AsioConfig {
    pub want_rate: Option<f64>,
    pub want_frames: Option<u32>,
    /// No callback for this long means the driver stalled: take the graph back.
    pub stall_timeout: Duration,
    /// How long to wait for a driver's `stop` before detaching its thread.
    pub stop_timeout: Duration,
    /// How often the supervisor and message loop wake to check progress.
    pub poll: Duration,
}

impl Default for AsioConfig {
    fn default() -> Self {
        Self {
            want_rate: None,
            want_frames: None,
            stall_timeout: Duration::from_millis(250),
            stop_timeout: Duration::from_millis(300),
            poll: Duration::from_millis(20),
        }
    }
}

pub type OpenDriver = Box<dyn FnMut(Option<f64>, Option<u32>) -> Result<Session, AsioError> + Send>;

#[cfg(windows)]
mod apartment {
    use echoline_io::asio::session::AsioError;
    use echoline_io::asio::win::{Sta, StaWake};
    use std::time::Duration;

    pub struct Apartment(Sta);
    impl Apartment {
        pub fn enter() -> Result<Self, AsioError> {
            Sta::enter().map(Self)
        }
    }

    pub struct Wake(StaWake);
    impl Wake {
        pub fn new() -> Result<Self, AsioError> {
            StaWake::new().map(Self)
        }
        pub fn signal(&self) {
            self.0.signal();
        }
        pub fn wait_and_pump(&self, timeout: Duration) {
            let ms = timeout.as_millis().clamp(1, u128::from(u32::MAX)) as u32;
            self.0.pump_and_wait(ms);
        }
    }
}

#[cfg(not(windows))]
mod apartment {
    use echoline_io::asio::session::AsioError;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    pub struct Apartment(());
    impl Apartment {
        pub fn enter() -> Result<Self, AsioError> {
            Ok(Self(()))
        }
    }

    pub struct Wake {
        flag: Mutex<bool>,
        cv: Condvar,
    }
    impl Wake {
        pub fn new() -> Result<Self, AsioError> {
            Ok(Self {
                flag: Mutex::new(false),
                cv: Condvar::new(),
            })
        }
        pub fn signal(&self) {
            *self.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.cv.notify_all();
        }
        pub fn wait_and_pump(&self, timeout: Duration) {
            let mut g = self.flag.lock().unwrap_or_else(|e| e.into_inner());
            if !*g {
                let (ng, _) = self.cv.wait_timeout(g, timeout).unwrap_or_else(|e| e.into_inner());
                g = ng;
            }
            *g = false;
        }
    }
}

use apartment::{Apartment, Wake};

struct GraphSlot {
    graph: Mutex<Option<Graph>>,
    reclaimed: Condvar,
}

impl GraphSlot {
    fn new() -> Self {
        Self {
            graph: Mutex::new(None),
            reclaimed: Condvar::new(),
        }
    }

    fn lend(&self, g: Graph) {
        *lock(&self.graph) = Some(g);
    }

    fn reclaim(&self) -> Option<Graph> {
        let g = lock(&self.graph).take();
        self.reclaimed.notify_all();
        g
    }

    fn wait_reclaimed(&self, stop_requested: &dyn Fn() -> bool) -> bool {
        let mut g = lock(&self.graph);
        while g.is_some() {
            if stop_requested() {
                return false;
            }
            let (ng, _) = self
                .reclaimed
                .wait_timeout(g, Duration::from_millis(5))
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
        true
    }

    /// Mixes one ASIO block if the clock thread has lent the graph; otherwise writes silence and
    /// never blocks.
    fn process(&self, ins: &[ChannelIn<'_>], outs: &mut [ChannelOut<'_>], frames: usize, time: f64, rate: f64) {
        if let Ok(mut guard) = self.graph.try_lock()
            && let Some(graph) = &mut *guard
        {
            graph.process_channels(ins, outs, frames, time, rate);
            return;
        }
        for o in outs {
            o.bytes.fill(0);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Opening,
    Ready {
        rate: u32,
        frames: usize,
        latency_frames: i32,
    },
    Running {
        rate: u32,
        frames: usize,
    },
    Reopening,
    Failed(String),
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    Start,
    ControlPanel,
    Stop,
}

struct DriverState {
    graph: GraphSlot,
    phase: Mutex<Phase>,
    phase_cv: Condvar,
    cmds: Mutex<VecDeque<Cmd>>,
    wake: Wake,
    callbacks: AtomicU64,
    stop_flag: AtomicBool,
}

impl DriverState {
    fn set_phase(&self, phase: Phase) {
        *lock(&self.phase) = phase;
        self.phase_cv.notify_all();
    }

    fn send(&self, cmd: Cmd) {
        if cmd == Cmd::Stop {
            self.stop_flag.store(true, Release);
        }
        lock(&self.cmds).push_back(cmd);
        self.wake.signal();
    }

    fn pop_cmd(&self) -> Option<Cmd> {
        lock(&self.cmds).pop_front()
    }
}

/// Allows other threads (such as a GUI request) to open the running ASIO driver's control panel.
#[derive(Default)]
pub struct AsioController {
    active: Mutex<Option<Arc<DriverState>>>,
}

impl AsioController {
    pub fn control_panel(&self) -> bool {
        if let Some(state) = lock(&self.active).clone() {
            state.send(Cmd::ControlPanel);
            true
        } else {
            false
        }
    }

    fn set(&self, state: Option<Arc<DriverState>>) {
        *lock(&self.active) = state;
    }
}

fn driver_thread(state: Arc<DriverState>, mut open: OpenDriver, cfg: AsioConfig) {
    let _apartment = match Apartment::enter() {
        Ok(a) => a,
        Err(e) => {
            state.set_phase(Phase::Failed(e.text));
            return;
        }
    };

    let (mut want_rate, mut want_frames) = (cfg.want_rate, cfg.want_frames);

    'open: loop {
        if state.stop_flag.load(Acquire) {
            state.set_phase(Phase::Stopped);
            break;
        }

        let mut session = match open(want_rate, want_frames) {
            Ok(s) => s,
            Err(e) => {
                state.set_phase(Phase::Failed(e.text));
                break;
            }
        };

        let rate = session.rate().round() as u32;
        let frames = session.frames();
        let (_, out_lat) = session.latencies();
        let mut started = false;

        state.set_phase(Phase::Ready {
            rate,
            frames,
            latency_frames: out_lat,
        });

        loop {
            while let Some(cmd) = state.pop_cmd() {
                match cmd {
                    Cmd::Stop => {
                        session.stop();
                        drop(session);
                        state.set_phase(Phase::Stopped);
                        break 'open;
                    }
                    Cmd::ControlPanel => {
                        let _ = session.control_panel();
                    }
                    Cmd::Start => {
                        if !started {
                            let s2 = state.clone();
                            let rate_f64 = f64::from(rate);
                            let res = session.start(Box::new(move |ins, outs, n, time| {
                                s2.callbacks.fetch_add(1, Relaxed);
                                s2.graph.process(ins, outs, n, time, rate_f64);
                            }));
                            if let Err(e) = res {
                                drop(session);
                                state.set_phase(Phase::Failed(e.text));
                                break 'open;
                            }
                            started = true;
                            state.set_phase(Phase::Running { rate, frames });
                        }
                    }
                }
            }

            if state.stop_flag.load(Acquire) {
                session.stop();
                drop(session);
                state.set_phase(Phase::Stopped);
                break 'open;
            }

            if started {
                let ev = session.events();
                if ev.panicked {
                    session.stop();
                    drop(session);
                    state.set_phase(Phase::Failed("ASIO audio callback panicked.".into()));
                    break 'open;
                }
                if ev.rate_changed.is_some() || ev.reset_requested || ev.buffer_size_changed.is_some() {
                    if let Some(r) = ev.rate_changed {
                        want_rate = Some(r);
                    }
                    if let Some(b) = ev.buffer_size_changed
                        && b > 0
                    {
                        want_frames = Some(b as u32);
                    }
                    state.set_phase(Phase::Reopening);
                    if !state.graph.wait_reclaimed(&|| state.stop_flag.load(Acquire)) {
                        session.stop();
                        drop(session);
                        state.set_phase(Phase::Stopped);
                        break 'open;
                    }
                    session.stop();
                    drop(session);
                    continue 'open;
                }
            }

            state.wake.wait_and_pump(cfg.poll);
        }
    }
}

fn reclaim_into(state: &DriverState, local: &mut Option<Graph>) {
    if local.is_none() {
        *local = Some(state.graph.reclaim().expect("graph was lent to ASIO"));
    }
}

fn set_running(s: &Shared, slot: usize, rate: u32, latency_frames: i32) {
    *lock(&s.slots[slot].status) = SlotStatus {
        text: "running".into(),
        rate,
        latency_ms: f64::from(latency_frames.max(0)) / f64::from(rate) * 1000.0,
        link: None,
    };
}

fn stop_driver(
    state: &DriverState,
    thread: Option<JoinHandle<()>>,
    local: &mut Option<Graph>,
    controller: Option<&AsioController>,
    stop_timeout: Duration,
) -> bool {
    if let Some(c) = controller {
        c.set(None);
    }
    reclaim_into(state, local);
    state.send(Cmd::Stop);

    let deadline = Instant::now() + stop_timeout;
    let mut phase = lock(&state.phase);
    let mut finished = matches!(*phase, Phase::Stopped | Phase::Failed(_));
    while !finished {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let (p, _) = state
            .phase_cv
            .wait_timeout(phase, left)
            .unwrap_or_else(|e| e.into_inner());
        phase = p;
        finished = matches!(*phase, Phase::Stopped | Phase::Failed(_));
    }
    drop(phase);

    if finished && let Some(t) = thread {
        let _ = t.join();
    }
    finished
}

#[derive(Debug)]
pub struct AsioOutcome {
    /// False if `driver.stop` or `control_panel` hung so the thread had to be detached.
    pub clean_stop: bool,
    pub result: Result<(), String>,
}

/// Runs A1 on an ASIO driver until the choice changes, the engine stops, or the driver fails.
/// Always returns `Graph` even if `driver.stop` or `control_panel` hangs.
pub fn run_asio_clock(
    s: &Shared,
    graph: Graph,
    generation: u32,
    open: OpenDriver,
    cfg: AsioConfig,
    controller: Option<&AsioController>,
) -> (Graph, AsioOutcome) {
    let slot = FIRST_BUS;
    let me = &s.slots[slot];
    let wake = match Wake::new() {
        Ok(w) => w,
        Err(e) => {
            return (
                graph,
                AsioOutcome {
                    clean_stop: true,
                    result: Err(e.text),
                },
            );
        }
    };
    let state = Arc::new(DriverState {
        graph: GraphSlot::new(),
        phase: Mutex::new(Phase::Opening),
        phase_cv: Condvar::new(),
        cmds: Mutex::new(VecDeque::new()),
        wake,
        callbacks: AtomicU64::new(0),
        stop_flag: AtomicBool::new(false),
    });

    let s_thread = state.clone();
    let thread = match std::thread::Builder::new()
        .name("Echoline ASIO".into())
        .spawn(move || driver_thread(s_thread, open, cfg))
    {
        Ok(t) => Some(t),
        Err(e) => {
            return (
                graph,
                AsioOutcome {
                    clean_stop: true,
                    result: Err(format!("ASIO thread failed: {e}")),
                },
            );
        }
    };
    if let Some(c) = controller {
        c.set(Some(state.clone()));
    }

    let mut local = Some(graph);
    let go_on = || !s.stopping() && me.generation.load(Acquire) == generation;

    loop {
        if !go_on() {
            let clean_stop = stop_driver(&state, thread, &mut local, controller, cfg.stop_timeout);
            return (
                local.unwrap(),
                AsioOutcome {
                    clean_stop,
                    result: Ok(()),
                },
            );
        }

        // Wait briefly for the initial/reset open before falling back to internal-clock ticks.
        {
            let p = lock(&state.phase);
            if matches!(*p, Phase::Opening | Phase::Reopening) {
                let _ = state
                    .phase_cv
                    .wait_timeout(p, cfg.poll)
                    .unwrap_or_else(|e| e.into_inner());
            }
        }

        let phase = lock(&state.phase).clone();
        match phase {
            Phase::Opening | Phase::Reopening => {
                reclaim_into(&state, &mut local);
                run_internal_clock(s, local.as_mut().unwrap(), generation, Some(cfg.poll));
            }
            Phase::Failed(err) => {
                let clean_stop = stop_driver(&state, thread, &mut local, controller, cfg.stop_timeout);
                return (
                    local.unwrap(),
                    AsioOutcome {
                        clean_stop,
                        result: Err(err),
                    },
                );
            }
            Phase::Stopped => {
                let clean_stop = stop_driver(&state, thread, &mut local, controller, cfg.stop_timeout);
                return (
                    local.unwrap(),
                    AsioOutcome {
                        clean_stop,
                        result: Ok(()),
                    },
                );
            }
            Phase::Ready {
                rate,
                frames,
                latency_frames,
            } => {
                reclaim_into(&state, &mut local);
                let mut g = local.take().unwrap();
                s.set_clock(&mut g, rate, frames, false);
                set_running(s, slot, rate, latency_frames);
                state.graph.lend(g);
                let mut last_cb = state.callbacks.load(Relaxed);
                let mut last_cb_at = Instant::now();
                state.send(Cmd::Start);

                // Supervise callbacks until reset, error, or stop.
                while go_on() {
                    let phase = lock(&state.phase).clone();
                    match phase {
                        Phase::Reopening => {
                            reclaim_into(&state, &mut local);
                            break;
                        }
                        Phase::Failed(err) => {
                            let clean_stop = stop_driver(&state, thread, &mut local, controller, cfg.stop_timeout);
                            return (
                                local.unwrap(),
                                AsioOutcome {
                                    clean_stop,
                                    result: Err(err),
                                },
                            );
                        }
                        Phase::Stopped => {
                            let clean_stop = stop_driver(&state, thread, &mut local, controller, cfg.stop_timeout);
                            return (
                                local.unwrap(),
                                AsioOutcome {
                                    clean_stop,
                                    result: Ok(()),
                                },
                            );
                        }
                        Phase::Ready { .. } | Phase::Running { .. } => {}
                        Phase::Opening => {}
                    }

                    let cb = state.callbacks.load(Relaxed);
                    if cb != last_cb {
                        last_cb = cb;
                        last_cb_at = Instant::now();
                        if let Some(mut g) = local.take() {
                            s.set_clock(&mut g, rate, frames, false);
                            set_running(s, slot, rate, latency_frames);
                            state.graph.lend(g);
                        }
                    } else if local.is_none() && last_cb_at.elapsed() >= cfg.stall_timeout {
                        reclaim_into(&state, &mut local);
                        s.set_status(slot, "waiting for ASIO callbacks");
                    }

                    if let Some(g) = local.as_mut() {
                        run_internal_clock(s, g, generation, Some(cfg.poll));
                    } else {
                        let p = lock(&state.phase);
                        if matches!(*p, Phase::Ready { .. } | Phase::Running { .. }) {
                            let _ = state
                                .phase_cv
                                .wait_timeout(p, cfg.poll)
                                .unwrap_or_else(|e| e.into_inner());
                        }
                    }
                }
            }
            Phase::Running { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CrashMarker, DeviceChoice, SLOTS, Saved};
    use crate::graph::Graph;
    use echoline_asio_abi::{
        Asio, Bool, BufferInfo, Callbacks, ChannelInfo, ClockSource, Error, Guid, Split64, Vtable, error, sample_type,
    };
    use echoline_io::format::{Sample, read_channel, write_channel};
    use echoline_mixer::State;
    use std::ffi::{c_char, c_void};
    use std::ptr::{self, NonNull};
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct DriverControl {
        opens: AtomicUsize,
        rate_bits: AtomicU64,
        paused: AtomicBool,
        pending_rate_bits: AtomicU64,
        pending_rate_dirty: AtomicBool,
        hang_stop: AtomicBool,
        release_stop: AtomicBool,
        block_panel: AtomicBool,
        panel_entered: AtomicBool,
        release_panel: AtomicBool,
        gate_lock: Mutex<()>,
        gate_cv: Condvar,
        last_out_peak: AtomicU64,
    }

    impl DriverControl {
        fn new(rate: f64) -> Arc<Self> {
            Arc::new(Self {
                rate_bits: AtomicU64::new(rate.to_bits()),
                ..Default::default()
            })
        }

        fn release_all(&self) {
            self.release_stop.store(true, Release);
            self.release_panel.store(true, Release);
            self.gate_cv.notify_all();
        }
    }

    #[repr(C)]
    struct FakeAsio {
        vtable: *const Vtable,
        ctrl: Arc<DriverControl>,
        frames: usize,
        in_bufs: Vec<[Vec<u8>; 2]>,
        out_bufs: Vec<[Vec<u8>; 2]>,
        callbacks: Option<Callbacks>,
        audio_stop: Arc<AtomicBool>,
        audio_thread: Option<JoinHandle<()>>,
    }

    impl FakeAsio {
        unsafe fn from_this<'a>(this: *mut Asio) -> &'a mut Self {
            unsafe { &mut *this.cast::<Self>() }
        }
    }

    unsafe extern "system" fn qi(_: *mut Asio, _: *const Guid, out: *mut *mut c_void) -> i32 {
        unsafe { *out = ptr::null_mut() };
        -2147467262
    }
    unsafe extern "system" fn add_ref(_: *mut Asio) -> u32 {
        2
    }
    unsafe extern "system" fn release(this: *mut Asio) -> u32 {
        drop(unsafe { Box::from_raw(this.cast::<FakeAsio>()) });
        0
    }
    unsafe extern "system" fn init(_: *mut Asio, _: *mut c_void) -> Bool {
        1
    }
    unsafe extern "system" fn get_driver_name(_: *mut Asio, name: *mut c_char) {
        let s = b"Fake ASIO\0";
        unsafe { ptr::copy_nonoverlapping(s.as_ptr().cast::<c_char>(), name, s.len()) };
    }
    unsafe extern "system" fn get_driver_version(_: *mut Asio) -> i32 {
        1
    }
    unsafe extern "system" fn get_error_message(_: *mut Asio, msg: *mut c_char) {
        unsafe { *msg = 0 };
    }
    unsafe extern "system" fn start(this: *mut Asio) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        let cb = d.callbacks.unwrap();
        let ctrl = d.ctrl.clone();
        let stop = Arc::new(AtomicBool::new(false));
        d.audio_stop = stop.clone();
        let out_ptrs: [usize; 2] = [d.out_bufs[0][0].as_ptr() as usize, d.out_bufs[0][1].as_ptr() as usize];
        let frames = d.frames;
        d.audio_thread = Some(std::thread::spawn(move || {
            let mut half = 0i32;
            while !stop.load(Acquire) {
                if ctrl.pending_rate_dirty.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    let new_rate = f64::from_bits(ctrl.pending_rate_bits.load(Relaxed));
                    ctrl.rate_bits.store(new_rate.to_bits(), Relaxed);
                    unsafe { (cb.sample_rate_did_change)(new_rate) };
                }
                if !ctrl.paused.load(Acquire) {
                    unsafe { (cb.buffer_switch)(half, 1) };
                    let bytes = unsafe { std::slice::from_raw_parts(out_ptrs[half as usize] as *const u8, frames * 4) };
                    let mut tmp = vec![[0.0; 8]; frames];
                    read_channel(Sample::Float32, bytes, &mut tmp, 0);
                    let peak = tmp.iter().map(|f| f[0].abs()).fold(0.0f32, f32::max);
                    ctrl.last_out_peak.store(f64::from(peak).to_bits(), Relaxed);
                    half = 1 - half;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }));
        error::OK
    }
    unsafe extern "system" fn stop(this: *mut Asio) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        d.audio_stop.store(true, Release);
        if let Some(t) = d.audio_thread.take() {
            let _ = t.join();
        }
        if d.ctrl.hang_stop.load(Acquire) {
            let mut g = lock(&d.ctrl.gate_lock);
            while !d.ctrl.release_stop.load(Acquire) {
                g = d.ctrl.gate_cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        }
        error::OK
    }
    unsafe extern "system" fn get_channels(this: *mut Asio, in_ch: *mut i32, out_ch: *mut i32) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        unsafe {
            *in_ch = d.in_bufs.len() as i32;
            *out_ch = d.out_bufs.len() as i32;
        }
        error::OK
    }
    unsafe extern "system" fn get_latencies(this: *mut Asio, in_lat: *mut i32, out_lat: *mut i32) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        unsafe {
            *in_lat = d.frames as i32;
            *out_lat = d.frames as i32;
        }
        error::OK
    }
    unsafe extern "system" fn get_buffer_size(
        this: *mut Asio,
        min: *mut i32,
        max: *mut i32,
        pref: *mut i32,
        gran: *mut i32,
    ) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        unsafe {
            *min = d.frames as i32;
            *max = d.frames as i32;
            *pref = d.frames as i32;
            *gran = 0;
        }
        error::OK
    }
    unsafe extern "system" fn can_sample_rate(_: *mut Asio, _: f64) -> Error {
        error::OK
    }
    unsafe extern "system" fn get_sample_rate(this: *mut Asio, rate: *mut f64) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        unsafe { *rate = f64::from_bits(d.ctrl.rate_bits.load(Relaxed)) };
        error::OK
    }
    unsafe extern "system" fn set_sample_rate(this: *mut Asio, rate: f64) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        d.ctrl.rate_bits.store(rate.to_bits(), Relaxed);
        error::OK
    }
    unsafe extern "system" fn get_clock_sources(_: *mut Asio, _: *mut ClockSource, n: *mut i32) -> Error {
        unsafe { *n = 0 };
        error::OK
    }
    unsafe extern "system" fn set_clock_source(_: *mut Asio, _: i32) -> Error {
        error::OK
    }
    unsafe extern "system" fn get_sample_position(_: *mut Asio, s: *mut Split64, t: *mut Split64) -> Error {
        unsafe {
            *s = Split64::default();
            *t = Split64::default();
        }
        error::OK
    }
    unsafe extern "system" fn get_channel_info(_: *mut Asio, info: *mut ChannelInfo) -> Error {
        let info = unsafe { &mut *info };
        info.is_active = 1;
        info.sample_type = sample_type::FLOAT32;
        error::OK
    }
    unsafe extern "system" fn create_buffers(
        this: *mut Asio,
        infos: *mut BufferInfo,
        count: i32,
        _: i32,
        callbacks: *const Callbacks,
    ) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        d.callbacks = Some(unsafe { *callbacks });
        let infos = unsafe { std::slice::from_raw_parts_mut(infos, count as usize) };
        for info in infos {
            let idx = info.channel as usize;
            let pair = if info.is_input != 0 {
                &mut d.in_bufs[idx]
            } else {
                &mut d.out_bufs[idx]
            };
            info.buffers = [pair[0].as_mut_ptr().cast(), pair[1].as_mut_ptr().cast()];
        }
        error::OK
    }
    unsafe extern "system" fn dispose_buffers(this: *mut Asio) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        d.callbacks = None;
        error::OK
    }
    unsafe extern "system" fn control_panel(this: *mut Asio) -> Error {
        let d = unsafe { FakeAsio::from_this(this) };
        if d.ctrl.block_panel.load(Acquire) {
            d.ctrl.panel_entered.store(true, Release);
            let mut g = lock(&d.ctrl.gate_lock);
            while !d.ctrl.release_panel.load(Acquire) {
                g = d.ctrl.gate_cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        }
        error::OK
    }
    unsafe extern "system" fn future(_: *mut Asio, _: i32, _: *mut c_void) -> Error {
        error::NOT_PRESENT
    }
    unsafe extern "system" fn output_ready(_: *mut Asio) -> Error {
        error::OK
    }

    static FAKE_VTABLE: Vtable = Vtable {
        query_interface: qi,
        add_ref,
        release,
        init,
        get_driver_name,
        get_driver_version,
        get_error_message,
        start,
        stop,
        get_channels,
        get_latencies,
        get_buffer_size,
        can_sample_rate,
        get_sample_rate,
        set_sample_rate,
        get_clock_sources,
        set_clock_source,
        get_sample_position,
        get_channel_info,
        create_buffers,
        dispose_buffers,
        control_panel,
        future,
        output_ready,
    };

    fn make_open(ctrl: Arc<DriverControl>, frames: usize, input_level: f32) -> OpenDriver {
        Box::new(move |want_rate, want_frames| {
            ctrl.opens.fetch_add(1, Relaxed);
            let mut in_bufs = vec![
                [vec![0u8; frames * 4], vec![0u8; frames * 4]],
                [vec![0u8; frames * 4], vec![0u8; frames * 4]],
            ];
            if input_level != 0.0 {
                let tone = vec![input_level; frames];
                write_channel(Sample::Float32, &tone, &mut in_bufs[0][0]);
                write_channel(Sample::Float32, &tone, &mut in_bufs[0][1]);
            }
            let d = Box::new(FakeAsio {
                vtable: &FAKE_VTABLE,
                ctrl: ctrl.clone(),
                frames,
                in_bufs,
                out_bufs: vec![
                    [vec![0u8; frames * 4], vec![0u8; frames * 4]],
                    [vec![0u8; frames * 4], vec![0u8; frames * 4]],
                ],
                callbacks: None,
                audio_stop: Arc::new(AtomicBool::new(false)),
                audio_thread: None,
            });
            let ptr = NonNull::new(Box::into_raw(d).cast::<Asio>()).unwrap();
            unsafe { Session::open(ptr, ptr::null_mut(), want_rate, want_frames) }
        })
    }

    fn test_shared() -> (Arc<Shared>, Graph) {
        let mut devices: [Option<DeviceChoice>; SLOTS] = std::array::from_fn(|_| None);
        devices[FIRST_BUS] = Some(DeviceChoice {
            id: "fake-asio".into(),
            asio: true,
            ..Default::default()
        });
        let saved = Saved {
            state: State::default(),
            devices,
            record_folder: None,
            record_prefix: None,
            vban: Default::default(),
        };
        let (s, mixer) = Shared::new(saved, None, CrashMarker::none());
        let (graph, _ends, _rec, _player) = Graph::new(mixer);
        (s, graph)
    }

    fn test_cfg() -> AsioConfig {
        AsioConfig {
            want_rate: None,
            want_frames: None,
            stall_timeout: Duration::from_millis(40),
            stop_timeout: Duration::from_millis(50),
            poll: Duration::from_millis(5),
        }
    }

    fn wait_until(pred: impl Fn() -> bool) {
        for _ in 0..400 {
            if pred() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for condition");
    }

    #[test]
    fn rate_change_reopens_driver_and_updates_mixer_clock() {
        let ctrl = DriverControl::new(48000.0);
        let (s, graph) = test_shared();
        let s2 = s.clone();
        let c2 = ctrl.clone();
        let t = std::thread::spawn(move || {
            let (g, out) = run_asio_clock(&s2, graph, 0, make_open(c2, 64, 0.2), test_cfg(), None);
            assert!(out.result.is_ok(), "{out:?}");
            g
        });

        wait_until(|| s.rate.load(Relaxed) == 48000 && !s.internal_clock.load(Relaxed));
        ctrl.pending_rate_bits.store(96000.0f64.to_bits(), Relaxed);
        ctrl.pending_rate_dirty.store(true, Release);

        wait_until(|| {
            s.rate.load(Relaxed) == 96000 && !s.internal_clock.load(Relaxed) && ctrl.opens.load(Relaxed) >= 2
        });
        s.stop.store(true, Release);
        let _g = t.join().unwrap();
    }

    #[test]
    fn callbacks_stop_falls_back_to_internal_clock() {
        let ctrl = DriverControl::new(44100.0);
        let (s, graph) = test_shared();
        let s2 = s.clone();
        let c2 = ctrl.clone();
        let t = std::thread::spawn(move || run_asio_clock(&s2, graph, 0, make_open(c2, 128, 0.2), test_cfg(), None));

        wait_until(|| !s.internal_clock.load(Relaxed) && s.rate.load(Relaxed) == 44100);
        ctrl.paused.store(true, Release);

        wait_until(|| s.internal_clock.load(Relaxed) && lock(&s.slots[FIRST_BUS].status).text.contains("waiting"));
        assert_eq!((s.rate.load(Relaxed), s.block.load(Relaxed)), (44100, 128));
        let before = s.control().meters().frames();
        wait_until(|| s.control().meters().frames() > before + 256);

        s.stop.store(true, Release);
        let (_g, out) = t.join().unwrap();
        assert!(out.result.is_ok(), "{out:?}");
    }

    #[test]
    fn driver_returns_takes_over_from_internal_clock() {
        let ctrl = DriverControl::new(48000.0);
        let (s, graph) = test_shared();
        let s2 = s.clone();
        let c2 = ctrl.clone();
        let t = std::thread::spawn(move || run_asio_clock(&s2, graph, 0, make_open(c2, 64, 0.25), test_cfg(), None));

        wait_until(|| !s.internal_clock.load(Relaxed));
        ctrl.paused.store(true, Release);
        wait_until(|| s.internal_clock.load(Relaxed));

        ctrl.last_out_peak.store(0.0f64.to_bits(), Relaxed);
        ctrl.paused.store(false, Release);
        wait_until(|| {
            !s.internal_clock.load(Relaxed)
                && lock(&s.slots[FIRST_BUS].status).text == "running"
                && f64::from_bits(ctrl.last_out_peak.load(Relaxed)) > 0.1
        });

        s.stop.store(true, Release);
        let (_g, out) = t.join().unwrap();
        assert!(out.result.is_ok(), "{out:?}");
    }

    #[test]
    fn stop_hangs_does_not_block_the_clock_thread() {
        let ctrl = DriverControl::new(48000.0);
        ctrl.hang_stop.store(true, Release);
        let (s, graph) = test_shared();
        let s2 = s.clone();
        let c2 = ctrl.clone();
        let t = std::thread::spawn(move || run_asio_clock(&s2, graph, 0, make_open(c2, 64, 0.2), test_cfg(), None));

        wait_until(|| !s.internal_clock.load(Relaxed));
        let started = Instant::now();
        s.slots[FIRST_BUS].generation.fetch_add(1, Release);
        let (_g, out) = t.join().unwrap();
        assert!(out.result.is_ok(), "{out:?}");
        assert!(!out.clean_stop);
        assert!(started.elapsed() < Duration::from_millis(500));
        ctrl.release_all();
    }

    #[test]
    fn control_panel_blocks_without_stopping_audio_or_exit() {
        let ctrl = DriverControl::new(48000.0);
        ctrl.block_panel.store(true, Release);
        let (s, graph) = test_shared();
        let controller = Arc::new(AsioController::default());
        let s2 = s.clone();
        let c2 = ctrl.clone();
        let ctl2 = controller.clone();
        let t =
            std::thread::spawn(move || run_asio_clock(&s2, graph, 0, make_open(c2, 64, 0.25), test_cfg(), Some(&ctl2)));

        wait_until(|| !s.internal_clock.load(Relaxed));
        assert!(controller.control_panel());
        wait_until(|| ctrl.panel_entered.load(Acquire));

        // Audio keeps running while the control panel blocks on the COM STA thread.
        let before = s.control().meters().frames();
        wait_until(|| s.control().meters().frames() > before + 256);
        assert!(f64::from_bits(ctrl.last_out_peak.load(Relaxed)) > 0.1);

        // Exiting/switching A1 still completes immediately without waiting for control_panel.
        let started = Instant::now();
        s.stop.store(true, Release);
        let (_g, out) = t.join().unwrap();
        assert!(out.result.is_ok(), "{out:?}");
        assert!(started.elapsed() < Duration::from_millis(500));
        ctrl.release_all();
    }

    #[test]
    fn failed_asio_driver_does_not_restart_in_a_loop() {
        let opens = Arc::new(AtomicUsize::new(0));
        let o2 = opens.clone();
        let (s, mut graph) = test_shared();
        let s2 = s.clone();
        let t = std::thread::spawn(move || {
            let open: OpenDriver = Box::new(move |_, _| {
                o2.fetch_add(1, Relaxed);
                Err(AsioError {
                    code: None,
                    text: "driver refused".into(),
                })
            });
            let (g, out) = run_asio_clock(&s2, graph, 0, open, test_cfg(), None);
            graph = g;
            assert!(out.clean_stop);
            assert!(out.result.is_err());
            run_internal_clock(&s2, &mut graph, 0, None);
            graph
        });

        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(opens.load(Relaxed), 1);
        s.stop.store(true, Release);
        let _g = t.join().unwrap();
    }
}
