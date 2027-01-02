//! Tests of `asio::Session` against an in-process fake ASIO COM driver.

use echoline_asio_abi::{
    Asio, Bool, BufferInfo, Callbacks, ChannelInfo, ClockSource, Error, Guid, Split64, Vtable, error, message,
    sample_type,
};
use echoline_io::asio::session::Session;
use echoline_io::format::{ChannelIn, ChannelOut, Sample, read_channel, write_channel};
use echoline_testkit::{CheckedAlloc, no_alloc};
use std::ffi::{c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst};

#[global_allocator]
static A: CheckedAlloc = CheckedAlloc;

#[derive(Default)]
struct FakeStats {
    refs: AtomicU32,
    disposed: AtomicBool,
    released: AtomicBool,
    output_ready_calls: AtomicUsize,
}

#[repr(C)]
struct FakeDriver {
    vtable: *const Vtable,
    stats: Arc<FakeStats>,
    frames: usize,
    rate: f64,
    in_bufs: Vec<[Vec<u8>; 2]>,
    out_bufs: Vec<[Vec<u8>; 2]>,
    callbacks: Option<Callbacks>,
    fire_on_start: bool,
    fire_on_stop: bool,
}

impl FakeDriver {
    fn create(stats: Arc<FakeStats>, frames: usize, in_ch: usize, out_ch: usize) -> NonNull<Asio> {
        stats.refs.store(1, SeqCst);
        let d = Box::new(Self {
            vtable: &FAKE_VTABLE,
            stats,
            frames,
            rate: 48000.0,
            in_bufs: (0..in_ch)
                .map(|_| [vec![0u8; frames * 4], vec![0u8; frames * 4]])
                .collect(),
            out_bufs: (0..out_ch)
                .map(|_| [vec![0xAAu8; frames * 4], vec![0xAAu8; frames * 4]])
                .collect(),
            callbacks: None,
            fire_on_start: false,
            fire_on_stop: false,
        });
        NonNull::new(Box::into_raw(d).cast::<Asio>()).unwrap()
    }

    unsafe fn from_this<'a>(this: *mut Asio) -> &'a mut Self {
        unsafe { &mut *this.cast::<Self>() }
    }

    fn callbacks(&self) -> Callbacks {
        self.callbacks.unwrap()
    }
}

unsafe extern "system" fn qi(_: *mut Asio, _: *const Guid, out: *mut *mut c_void) -> i32 {
    unsafe { *out = ptr::null_mut() };
    -2147467262 // E_NOINTERFACE
}

unsafe extern "system" fn add_ref(this: *mut Asio) -> u32 {
    let d = unsafe { FakeDriver::from_this(this) };
    d.stats.refs.fetch_add(1, SeqCst) + 1
}

unsafe extern "system" fn release(this: *mut Asio) -> u32 {
    let d = unsafe { FakeDriver::from_this(this) };
    let prev = d.stats.refs.fetch_sub(1, SeqCst);
    if prev == 1 {
        d.stats.released.store(true, SeqCst);
        drop(unsafe { Box::from_raw(this.cast::<FakeDriver>()) });
    }
    prev - 1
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
    let d = unsafe { FakeDriver::from_this(this) };
    if d.fire_on_start
        && let Some(cb) = d.callbacks
    {
        unsafe { (cb.buffer_switch)(0, 1) };
    }
    error::OK
}

unsafe extern "system" fn stop(this: *mut Asio) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    if d.fire_on_stop
        && let Some(cb) = d.callbacks
    {
        unsafe { (cb.buffer_switch)(1, 1) };
    }
    error::OK
}

unsafe extern "system" fn get_channels(this: *mut Asio, in_ch: *mut i32, out_ch: *mut i32) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    unsafe {
        *in_ch = d.in_bufs.len() as i32;
        *out_ch = d.out_bufs.len() as i32;
    }
    error::OK
}

unsafe extern "system" fn get_latencies(this: *mut Asio, in_lat: *mut i32, out_lat: *mut i32) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    unsafe {
        *in_lat = d.frames as i32;
        *out_lat = (d.frames * 2) as i32;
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
    let d = unsafe { FakeDriver::from_this(this) };
    unsafe {
        *min = 64;
        *max = 1024;
        *pref = d.frames as i32;
        *gran = -1;
    }
    error::OK
}

unsafe extern "system" fn can_sample_rate(_: *mut Asio, rate: f64) -> Error {
    if [44100.0, 48000.0, 96000.0].contains(&rate) {
        error::OK
    } else {
        error::INVALID_MODE
    }
}

unsafe extern "system" fn get_sample_rate(this: *mut Asio, rate: *mut f64) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    unsafe { *rate = d.rate };
    error::OK
}

unsafe extern "system" fn set_sample_rate(this: *mut Asio, rate: f64) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    d.rate = rate;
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

unsafe extern "system" fn get_channel_info(this: *mut Asio, info: *mut ChannelInfo) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    let info = unsafe { &mut *info };
    info.is_active = 1;
    info.sample_type = if info.is_input != 0 {
        sample_type::INT32
    } else {
        sample_type::FLOAT32
    };
    let max = if info.is_input != 0 {
        d.in_bufs.len()
    } else {
        d.out_bufs.len()
    };
    if (info.channel as usize) < max {
        error::OK
    } else {
        error::INVALID_PARAMETER
    }
}

unsafe extern "system" fn create_buffers(
    this: *mut Asio,
    infos: *mut BufferInfo,
    count: i32,
    frames: i32,
    callbacks: *const Callbacks,
) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    assert_eq!(frames as usize, d.frames);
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
    let d = unsafe { FakeDriver::from_this(this) };
    d.stats.disposed.store(true, SeqCst);
    d.callbacks = None;
    error::OK
}

unsafe extern "system" fn control_panel(_: *mut Asio) -> Error {
    error::OK
}

unsafe extern "system" fn future(_: *mut Asio, _: i32, _: *mut c_void) -> Error {
    error::NOT_PRESENT
}

unsafe extern "system" fn output_ready(this: *mut Asio) -> Error {
    let d = unsafe { FakeDriver::from_this(this) };
    d.stats.output_ready_calls.fetch_add(1, SeqCst);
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

fn passthrough(ins: &[ChannelIn<'_>], outs: &mut [ChannelOut<'_>], frames: usize, _time: f64) {
    let mut tmp = [[0.0f32; 8]; 256];
    assert!(frames <= tmp.len());
    for (c, (i, o)) in ins.iter().zip(outs.iter_mut()).enumerate() {
        read_channel(i.sample, i.bytes, &mut tmp[..frames], c);
        // Copy channel `c` back into a small stack slice without allocating.
        let mut mono = [0.0f32; 256];
        for (m, f) in mono[..frames].iter_mut().zip(&tmp[..frames]) {
            *m = f[c];
        }
        write_channel(o.sample, &mono[..frames], o.bytes);
    }
}

#[test]
fn normal_session_and_time_info_run_without_allocating() {
    let stats = Arc::new(FakeStats::default());
    let ptr = FakeDriver::create(stats.clone(), 128, 2, 2);
    let drv = unsafe { &mut *ptr.as_ptr().cast::<FakeDriver>() };
    let samples: Vec<f32> = (0..128).map(|i| (i as f32 - 64.0) * 0.01).collect();
    write_channel(Sample::Int32, &samples, &mut drv.in_bufs[0][0]);
    write_channel(Sample::Int32, &samples, &mut drv.in_bufs[1][1]);

    let mut session = unsafe { Session::open(ptr, ptr::null_mut(), Some(48000.0), Some(128)) }.unwrap();
    assert_eq!(session.driver_name(), "Fake ASIO");
    assert_eq!(session.rate(), 48000.0);
    assert_eq!(session.frames(), 128);
    assert_eq!(session.latencies(), (128, 256));
    assert_eq!(session.input_formats(), &[Sample::Int32, Sample::Int32]);
    assert_eq!(session.output_formats(), &[Sample::Float32, Sample::Float32]);

    session.start(Box::new(passthrough)).unwrap();
    let cb = drv.callbacks();
    let mut time = unsafe { std::mem::zeroed() };
    no_alloc(|| unsafe {
        (cb.buffer_switch)(0, 1);
        (cb.buffer_switch_time_info)(&mut time, 1, 1);
    });

    let ev = session.events();
    assert_eq!(ev.callbacks, 2);
    assert!(!ev.panicked);
    assert_eq!(stats.output_ready_calls.load(SeqCst), 2);

    let mut out0 = [[0.0; 8]; 128];
    read_channel(Sample::Float32, &drv.out_bufs[0][0], &mut out0, 0);
    for i in 0..128 {
        assert!((out0[i][0] - samples[i]).abs() < 1e-6);
    }

    drop(session);
    assert!(stats.disposed.load(SeqCst));
    assert!(stats.released.load(SeqCst));
}

#[test]
fn callback_before_start_returns_and_during_stop_behave_safely() {
    let stats = Arc::new(FakeStats::default());
    let ptr = FakeDriver::create(stats, 64, 1, 1);
    let drv = unsafe { &mut *ptr.as_ptr().cast::<FakeDriver>() };
    drv.fire_on_start = true;
    drv.fire_on_stop = true;
    let signal: Vec<f32> = (0..64).map(|i| i as f32 * 0.01).collect();
    write_channel(Sample::Int32, &signal, &mut drv.in_bufs[0][0]);

    let mut session = unsafe { Session::open(ptr, ptr::null_mut(), None, None) }.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    session
        .start(Box::new(move |ins, outs, frames, t| {
            c2.fetch_add(1, SeqCst);
            passthrough(ins, outs, frames, t);
        }))
        .unwrap();

    // `start` fired half 0 synchronously before returning.
    assert_eq!(calls.load(SeqCst), 1);
    let mut out0 = [[0.0; 8]; 64];
    read_channel(Sample::Float32, &drv.out_bufs[0][0], &mut out0, 0);
    assert!((out0[10][0] - 0.1).abs() < 1e-6);

    // `stop` fires half 1 synchronously: the handler is skipped and half 1 becomes silence.
    session.stop();
    assert_eq!(calls.load(SeqCst), 1);
    assert!(drv.out_bufs[0][1].iter().all(|&b| b == 0));
}

#[test]
fn reentry_is_ignored_and_gives_silence() {
    let stats = Arc::new(FakeStats::default());
    let ptr = FakeDriver::create(stats, 64, 1, 1);
    let drv = unsafe { &mut *ptr.as_ptr().cast::<FakeDriver>() };
    let signal: Vec<f32> = (0..64).map(|i| (i + 1) as f32 * 0.01).collect();
    write_channel(Sample::Int32, &signal, &mut drv.in_bufs[0][0]);

    let mut session = unsafe { Session::open(ptr, ptr::null_mut(), None, None) }.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let cb_holder = Arc::new(std::sync::Mutex::new(None::<Callbacks>));
    let cb_in = cb_holder.clone();
    session
        .start(Box::new(move |ins, outs, frames, t| {
            c2.fetch_add(1, SeqCst);
            let cb = *cb_in.lock().unwrap();
            if let Some(cb) = cb {
                unsafe { (cb.buffer_switch)(1, 1) };
                unsafe { (cb.buffer_switch)(0, 1) };
            }
            passthrough(ins, outs, frames, t);
        }))
        .unwrap();
    let cb = drv.callbacks();
    *cb_holder.lock().unwrap() = Some(cb);
    unsafe { (cb.buffer_switch)(0, 1) };

    assert_eq!(calls.load(SeqCst), 1);
    assert!(drv.out_bufs[0][1].iter().all(|&b| b == 0));
    let mut out0 = [[0.0; 8]; 64];
    read_channel(Sample::Float32, &drv.out_bufs[0][0], &mut out0, 0);
    assert!((out0[0][0] - 0.01).abs() < 1e-6);
}

#[test]
fn reset_and_messages_from_audio_thread_are_recorded_without_allocating() {
    let stats = Arc::new(FakeStats::default());
    let ptr = FakeDriver::create(stats.clone(), 64, 1, 1);
    let drv = unsafe { &mut *ptr.as_ptr().cast::<FakeDriver>() };
    let mut session = unsafe { Session::open(ptr, ptr::null_mut(), None, None) }.unwrap();

    let cb_holder = Arc::new(std::sync::Mutex::new(None::<Callbacks>));
    let cb_in = cb_holder.clone();
    session
        .start(Box::new(move |_, outs, _, _| {
            let cb = cb_in.lock().unwrap().unwrap();
            assert_eq!(
                unsafe {
                    (cb.message)(
                        message::SELECTOR_SUPPORTED,
                        message::RESET_REQUEST,
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                },
                1
            );
            assert_eq!(
                unsafe { (cb.message)(message::ENGINE_VERSION, 0, ptr::null_mut(), ptr::null_mut()) },
                2
            );
            assert_eq!(
                unsafe { (cb.message)(message::RESET_REQUEST, 0, ptr::null_mut(), ptr::null_mut()) },
                1
            );
            assert_eq!(
                unsafe { (cb.message)(message::RESYNC_REQUEST, 0, ptr::null_mut(), ptr::null_mut()) },
                1
            );
            assert_eq!(
                unsafe { (cb.message)(message::LATENCIES_CHANGED, 0, ptr::null_mut(), ptr::null_mut()) },
                1
            );
            assert_eq!(
                unsafe { (cb.message)(message::OVERLOAD, 0, ptr::null_mut(), ptr::null_mut()) },
                1
            );
            unsafe { (cb.sample_rate_did_change)(96000.0) };
            outs[0].bytes.fill(0);
        }))
        .unwrap();

    let cb = drv.callbacks();
    *cb_holder.lock().unwrap() = Some(cb);
    no_alloc(|| unsafe { (cb.buffer_switch)(0, 1) });

    assert!(!stats.disposed.load(SeqCst));
    let ev = session.events();
    assert!(ev.reset_requested);
    assert!(ev.latencies_changed);
    assert_eq!(ev.rate_changed, Some(96000.0));
    assert_eq!(ev.resyncs, 1);
    assert_eq!(ev.overloads, 1);
    assert_eq!(ev.callbacks, 1);

    // One-shot flags reset on read.
    let ev2 = session.events();
    assert!(!ev2.reset_requested);
    assert!(!ev2.latencies_changed);
    assert_eq!(ev2.rate_changed, None);
}

#[test]
fn panic_in_callback_gives_silence_and_disables_later_calls() {
    let stats = Arc::new(FakeStats::default());
    let ptr = FakeDriver::create(stats, 64, 1, 1);
    let drv = unsafe { &mut *ptr.as_ptr().cast::<FakeDriver>() };
    let mut session = unsafe { Session::open(ptr, ptr::null_mut(), None, None) }.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    session
        .start(Box::new(move |_, outs, _, _| {
            c2.fetch_add(1, SeqCst);
            outs[0].bytes.fill(0x55);
            panic!("simulated bug in audio handler");
        }))
        .unwrap();

    let cb = drv.callbacks();
    unsafe { (cb.buffer_switch)(0, 1) };
    unsafe { (cb.buffer_switch)(1, 1) };

    assert_eq!(calls.load(SeqCst), 1);
    assert!(drv.out_bufs[0][0].iter().all(|&b| b == 0));
    assert!(drv.out_bufs[0][1].iter().all(|&b| b == 0));
    assert!(session.events().panicked);
}

#[test]
fn two_sessions_use_independent_slots() {
    let s1 = Arc::new(FakeStats::default());
    let s2 = Arc::new(FakeStats::default());
    let p1 = FakeDriver::create(s1, 64, 1, 1);
    let p2 = FakeDriver::create(s2, 64, 1, 1);
    let d1 = unsafe { &mut *p1.as_ptr().cast::<FakeDriver>() };
    let d2 = unsafe { &mut *p2.as_ptr().cast::<FakeDriver>() };
    write_channel(Sample::Int32, &[0.25; 64], &mut d1.in_bufs[0][0]);
    write_channel(Sample::Int32, &[-0.5; 64], &mut d2.in_bufs[0][0]);

    let mut sess1 = unsafe { Session::open(p1, ptr::null_mut(), None, None) }.unwrap();
    let mut sess2 = unsafe { Session::open(p2, ptr::null_mut(), None, None) }.unwrap();
    sess1.start(Box::new(passthrough)).unwrap();
    sess2.start(Box::new(passthrough)).unwrap();

    unsafe { (d1.callbacks().buffer_switch)(0, 1) };
    unsafe { (d2.callbacks().buffer_switch)(0, 1) };
    unsafe { (d2.callbacks().buffer_switch)(0, 1) };

    assert_eq!(sess1.events().callbacks, 1);
    assert_eq!(sess2.events().callbacks, 2);

    let (mut o1, mut o2) = ([[0.0; 8]; 64], [[0.0; 8]; 64]);
    read_channel(Sample::Float32, &d1.out_bufs[0][0], &mut o1, 0);
    read_channel(Sample::Float32, &d2.out_bufs[0][0], &mut o2, 0);
    assert!((o1[0][0] - 0.25).abs() < 1e-6);
    assert!((o2[0][0] + 0.5).abs() < 1e-6);
}
