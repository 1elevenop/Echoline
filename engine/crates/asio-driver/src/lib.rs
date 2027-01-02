//! 64-bit in-process ASIO driver. The host serializes control methods on its COM
//! apartment. Only the atomic clock is shared with the callback thread. The host
//! owns the callback table and may access its buffer half only during a switch.
#![cfg(windows)]
#![allow(unsafe_op_in_unsafe_fn)]
use echoline_asio_abi::{error::*, *};
use echoline_asio_link::{
    ipc::{Client, Port},
    slot_state,
};
use std::{
    ffi::{c_char, c_void},
    ptr::{copy_nonoverlapping, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
mod com;
type This = *mut Asio;
struct Clock {
    quit: AtomicBool,
    pos: AtomicU64,
    nanos: AtomicU64,
    measured: AtomicU32,
}
#[repr(C)]
struct Driver {
    base: Asio,
    refs: AtomicU32,
    device: usize,
    clock: Arc<Clock>,
    buffers: Option<Buffers>,
    worker: Option<JoinHandle<()>>,
}
// The SDK permits null optional callback slots. Decode only the two functions
// we call. Never construct a Rust function pointer from a null time-info hook.
#[repr(C, packed(4))]
struct HostTable {
    switch: Option<unsafe extern "C" fn(i32, i32)>,
    rate: usize,
    message: Option<unsafe extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32>,
    time: usize,
}
#[derive(Clone, Copy)]
struct Host {
    buffer_switch: unsafe extern "C" fn(i32, i32),
    message: unsafe extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32,
}
struct Buffers {
    callbacks: Host,
    frames: usize,
    data: Vec<Vec<f32>>,
    active: [bool; 16],
}
impl Driver {
    fn make(device: usize) -> This {
        com::OBJECTS.fetch_add(1, Relaxed);
        Box::into_raw(Box::new(Self {
            base: Asio { vtable: &TABLE },
            refs: AtomicU32::new(1),
            device,
            clock: Arc::new(Clock {
                quit: AtomicBool::new(false),
                pos: AtomicU64::new(0),
                nanos: AtomicU64::new(0),
                measured: AtomicU32::new(0),
            }),
            buffers: None,
            worker: None,
        }))
        .cast()
    }
    fn rate(&self) -> u32 {
        Port::open(self.device * 4, None)
            .map(|p| p.data().rate.load(Acquire))
            .unwrap_or(48000)
            .clamp(8000, 384000)
    }
    fn halt(&mut self) {
        if let Some(t) = self.worker.take() {
            self.clock.quit.store(true, Release);
            t.thread().unpark();
            if t.thread().id() != thread::current().id() {
                let _ = t.join();
            }
        }
    }
}
impl Drop for Driver {
    fn drop(&mut self) {
        self.halt();
        com::OBJECTS.fetch_sub(1, Release);
    }
}
unsafe fn driver<'a>(p: This) -> &'a Driver {
    &*p.cast::<Driver>()
}
unsafe fn label(dst: *mut c_char, name: &str) {
    // All labels below are ASCII and fit the SDK's 32-byte fields.
    if !dst.is_null() {
        let n = name.len().min(31);
        copy_nonoverlapping(name.as_ptr(), dst.cast(), n);
        *dst.add(n) = 0;
    }
}
unsafe extern "system" fn query_interface(p: This, id: *const Guid, out: *mut *mut c_void) -> i32 {
    if id.is_null() || out.is_null() {
        return com::POINTER;
    }
    *out = null_mut();
    if *id != com::UNKNOWN && *id != com::class(driver(p).device) {
        return com::NO_INTERFACE;
    }
    add_ref(p);
    *out = p.cast();
    0
}
unsafe extern "system" fn add_ref(p: This) -> u32 {
    driver(p).refs.fetch_add(1, Relaxed) + 1
}
unsafe extern "system" fn release(p: This) -> u32 {
    let n = driver(p).refs.fetch_sub(1, AcqRel) - 1;
    if n == 0 {
        drop(Box::from_raw(p.cast::<Driver>()));
    }
    n
}
unsafe extern "system" fn init(_: This, _: *mut c_void) -> Bool {
    1
}
unsafe extern "system" fn get_driver_name(p: This, dst: *mut c_char) {
    label(dst, &format!("Echoline Virtual {}", driver(p).device + 1))
}
unsafe extern "system" fn get_driver_version(_: This) -> i32 {
    1
}
unsafe extern "system" fn get_error_message(_: This, dst: *mut c_char) {
    label(dst, "Check mixer rate and clients")
}
unsafe extern "system" fn get_channels(_: This, a: *mut i32, b: *mut i32) -> Error {
    if a.is_null() || b.is_null() {
        return INVALID_PARAMETER;
    }
    *a = 8;
    *b = 8;
    OK
}
unsafe extern "system" fn get_latencies(p: This, a: *mut i32, b: *mut i32) -> Error {
    if a.is_null() || b.is_null() {
        return INVALID_PARAMETER;
    }
    let d = driver(p);
    let n = d.buffers.as_ref().map_or(128, |x| x.frames);
    let e = Port::open(d.device * 4, None).map_or(480, |p| p.data().engine_block.load(Acquire).clamp(1, 4096) as usize);
    // Without a measurement, round the priming threshold to a clock block.
    // The two latency values sum to the measured B-to-strip round trip.
    let actual = d.clock.measured.load(Acquire) as usize;
    let predicted = echoline_asio_link::target_delay(e, n, 0.90).div_ceil(e) * e;
    let total = if actual == 0 { predicted } else { actual };
    *a = n as i32;
    *b = total.saturating_sub(n) as i32;
    OK
}
unsafe extern "system" fn get_buffer_size(_: This, a: *mut i32, b: *mut i32, c: *mut i32, d: *mut i32) -> Error {
    if a.is_null() || b.is_null() || c.is_null() || d.is_null() {
        return INVALID_PARAMETER;
    }
    *a = 32;
    *b = 4096;
    *c = 128;
    *d = -1;
    OK
}
unsafe extern "system" fn can_sample_rate(p: This, r: f64) -> Error {
    if r == driver(p).rate() as f64 { OK } else { NO_CLOCK }
}
unsafe extern "system" fn get_sample_rate(p: This, r: *mut f64) -> Error {
    if r.is_null() {
        return INVALID_PARAMETER;
    }
    *r = driver(p).rate() as f64;
    OK
}
unsafe extern "system" fn get_clock_sources(_: This, x: *mut ClockSource, n: *mut i32) -> Error {
    if n.is_null() || x.is_null() || *n < 1 {
        return INVALID_PARAMETER;
    }
    *n = 1;
    *x = ClockSource {
        index: 0,
        channel: -1,
        group: -1,
        is_current: 1,
        name: [0; 32],
    };
    label((*x).name.as_mut_ptr(), "Echoline A1");
    OK
}
unsafe extern "system" fn set_clock_source(_: This, i: i32) -> Error {
    if i == 0 { OK } else { INVALID_PARAMETER }
}
unsafe extern "system" fn get_sample_position(p: This, s: *mut Split64, t: *mut Split64) -> Error {
    if s.is_null() || t.is_null() {
        return INVALID_PARAMETER;
    }
    let c = &(*p.cast::<Driver>()).clock;
    *s = c.pos.load(Acquire).into();
    *t = c.nanos.load(Relaxed).into();
    OK
}
unsafe extern "system" fn get_channel_info(p: This, x: *mut ChannelInfo) -> Error {
    if x.is_null() || !(0..8).contains(&{ (*x).channel }) {
        return INVALID_PARAMETER;
    }
    let n = (*x).channel as usize;
    let input = (*x).is_input != 0;
    (*x).is_active = driver(p)
        .buffers
        .as_ref()
        .is_some_and(|b| b.active[n + if input { 0 } else { 8 }]) as i32;
    (*x).sample_type = sample_type::FLOAT32;
    (*x).group = 0;
    let device = driver(p).device;
    let path = if input {
        format!("B{}", device + 1)
    } else {
        format!("Strip {}", device + 6)
    };
    label((*x).name.as_mut_ptr(), &format!("{path} / {}", n + 1));
    OK
}
unsafe extern "system" fn create_buffers(
    p: This,
    x: *mut BufferInfo,
    count: i32,
    n: i32,
    cb: *const Callbacks,
) -> Error {
    let d = &mut *p.cast::<Driver>();
    if d.buffers.is_some() {
        return INVALID_MODE;
    }
    if !(1..=16).contains(&count)
        || !(32..=4096).contains(&n)
        || !n.cast_unsigned().is_power_of_two()
        || cb.is_null()
        || x.is_null()
    {
        return INVALID_PARAMETER;
    }
    let host = cb.cast::<HostTable>();
    let (Some(buffer_switch), Some(message)) = ((*host).switch, (*host).message) else {
        return INVALID_PARAMETER;
    };
    let mut b = Buffers {
        callbacks: Host { buffer_switch, message },
        frames: n as usize,
        data: (0..16).map(|_| vec![0.; 2 * n as usize]).collect(),
        active: [false; 16],
    };
    let channels = std::slice::from_raw_parts_mut(x, count as usize);
    for ch in channels.iter() {
        if !(0..8).contains(&{ ch.channel }) {
            return INVALID_PARAMETER;
        }
        let index = ch.channel as usize + if ch.is_input != 0 { 0 } else { 8 };
        if std::mem::replace(&mut b.active[index], true) {
            return INVALID_PARAMETER;
        }
    }
    for ch in channels {
        let ptr = b.data[ch.channel as usize + if ch.is_input != 0 { 0 } else { 8 }].as_mut_ptr();
        ch.buffers = [ptr.cast(), ptr.add(b.frames).cast()];
    }
    d.buffers = Some(b);
    OK
}
unsafe extern "system" fn stop(p: This) -> Error {
    (*p.cast::<Driver>()).halt();
    OK
}
unsafe extern "system" fn dispose_buffers(p: This) -> Error {
    stop(p);
    (*p.cast::<Driver>()).buffers = None;
    OK
}
unsafe extern "system" fn control_panel(_: This) -> Error {
    NOT_PRESENT
}
unsafe extern "system" fn future(_: This, _: i32, _: *mut c_void) -> Error {
    NOT_PRESENT
}
unsafe extern "system" fn output_ready(_: This) -> Error {
    NOT_PRESENT
}
static TABLE: Vtable = Vtable {
    query_interface,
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
    set_sample_rate: can_sample_rate,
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

// The callback thread borrows stable host buffers until stop joins it.
// Pass addresses rather than references since the host writes through its own pointers.
struct Stream {
    planes: [usize; 16],
    cb: Host,
    n: usize,
    rate: u32,
    device: usize,
    clock: Arc<Clock>,
    input: Vec<echoline_dsp::Frame>,
    output: Vec<echoline_dsp::Frame>,
}

unsafe extern "system" fn start(p: This) -> Error {
    let d = &mut *p.cast::<Driver>();
    if d.worker.is_some() {
        return INVALID_MODE;
    }
    let rate = d.rate();
    let Some(b) = &mut d.buffers else { return INVALID_MODE };
    let n = b.frames;
    let device = d.device;
    let mut client = Client::claim(device, n);
    // A rapid transport restart may precede the next mixer block.
    if client.is_none() && Port::open(device * 4, None).is_ok() {
        for _ in 0..8 {
            thread::sleep(Duration::from_millis(2));
            client = Client::claim(device, n);
            if client.is_some() {
                break;
            }
        }
    }
    if client.is_none() && Port::open(device * 4, None).is_ok() {
        return HARDWARE;
    }
    let clock = d.clock.clone();
    clock.quit.store(false, Release);
    clock.pos.store(0, Relaxed);
    clock.nanos.store(0, Relaxed);
    clock.measured.store(0, Relaxed);
    let stream = Stream {
        planes: std::array::from_fn(|i| b.data[i].as_mut_ptr() as usize),
        cb: b.callbacks,
        n,
        rate,
        device,
        clock,
        input: vec![[0.; 8]; n],
        output: vec![[0.; 8]; n],
    };
    match thread::Builder::new()
        .name("Echoline Virtual".into())
        .spawn(move || stream.run(client))
    {
        Ok(t) => {
            d.worker = Some(t);
            OK
        }
        Err(_) => HARDWARE,
    }
}

impl Stream {
    fn run(mut self, mut client: Option<Client>) {
        let mut half = 0;
        let mut position = 0u64;
        let start = Instant::now();
        let period = Duration::from_secs_f64(self.n as f64 / self.rate as f64);
        let mut deadline = start;
        let mut retry = start;
        let mut last_progress = start;
        let mut seq = 0;
        let mut epoch = None;
        let mut reset_sent = false;
        while !self.clock.quit.load(Acquire) {
            let mut linked = false;
            self.input.fill([0.; 8]);
            if let Some(c) = &client {
                let s = c.0.data();
                if !c.owns_slot() {
                    client = None;
                    epoch = None;
                    continue;
                }
                self.clock.measured.store(
                    s.delay_frames.load(Acquire).min(echoline_asio_link::CAP as u32),
                    Release,
                );
                let current = s.engine_seq.load(Acquire);
                if current != seq {
                    seq = current;
                    last_progress = Instant::now();
                }
                if s.state.load(Acquire) != slot_state::ACTIVE || last_progress.elapsed() > Duration::from_millis(500) {
                    client = None;
                    retry = Instant::now() + Duration::from_secs(1);
                    epoch = None;
                } else {
                    let generation = s.generation.load(Acquire);
                    let rate = s.rate.load(Acquire);
                    if rate != self.rate || epoch.is_some_and(|old| old != generation) {
                        let changed = rate != self.rate;
                        client = None;
                        epoch = None;
                        retry = Instant::now() + Duration::from_millis(250);
                        if !reset_sent {
                            reset_sent = true;
                            // Ask the host to renegotiate outside the buffer callback.
                            unsafe {
                                (self.cb.message)(message::RESET_REQUEST, 0, null_mut(), null_mut());
                            }
                        }
                        // Keep the callback clock alive if reset was declined.
                        // A changed block may reconnect immediately at the same rate.
                        if changed {
                            retry = Instant::now() + Duration::from_millis(500);
                        }
                        continue;
                    }
                    reset_sent = false;
                    epoch = Some(generation);
                    if s.to_daw.available() < self.n {
                        c.0.wait(20);
                        continue;
                    }
                    s.to_daw.read(&mut self.input);
                    linked = true;
                }
            } else if Instant::now() >= retry {
                retry = Instant::now() + Duration::from_millis(250);
                client = Client::claim(self.device, self.n);
                if client.is_some() {
                    last_progress = Instant::now();
                    continue;
                }
            }
            if self.clock.quit.load(Acquire) {
                break;
            }
            self.clock.nanos.store(start.elapsed().as_nanos() as u64, Relaxed);
            self.clock.pos.store(position, Release);
            // The buffers are allocated once by create_buffers, and cannot be
            // freed until dispose_buffers has joined this thread.
            unsafe {
                let offset = half * self.n;
                for c in 0..8 {
                    let dst = (self.planes[c] as *mut f32).add(offset);
                    for (i, frame) in self.input.iter().enumerate() {
                        *dst.add(i) = frame[c];
                    }
                }
                (self.cb.buffer_switch)(half as i32, 1);
                for c in 0..8 {
                    let src = (self.planes[8 + c] as *const f32).add(offset);
                    for (i, frame) in self.output.iter_mut().enumerate() {
                        frame[c] = *src.add(i);
                    }
                }
            }
            half ^= 1;
            position = position.wrapping_add(self.n as u64);
            if let Some(c) = &client {
                let s = c.0.data();
                if linked && s.state.load(Acquire) == slot_state::ACTIVE && c.owns_slot() {
                    if s.from_daw.write(&self.output) != self.n {
                        s.late_blocks.fetch_add(1, Relaxed);
                    }
                    s.client_seq.fetch_add(1, Release);
                }
                deadline = Instant::now();
            } else {
                deadline += period;
                let now = Instant::now();
                if deadline > now {
                    thread::park_timeout(deadline - now);
                } else {
                    deadline = now;
                }
            }
        }
    }
}
