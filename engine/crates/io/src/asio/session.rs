//! One open ASIO driver session and its static host-callback slots.
//!
//! All four ASIO host callbacks omit a user-data pointer, so the engine keeps a fixed table of
//! static callback wrappers—one set per slot. A session claims a free slot on open and releases it
//! after `dispose_buffers` and `release` finish.

use super::{Sizes, beat::Beat, sample};
use crate::format::{ChannelIn, ChannelOut, Sample};
use crate::time::{flush_denormals, now};
use echoline_asio_abi::{
    Asio, Bool, BufferInfo, Callbacks, ChannelInfo, DRIVER_NAME, ERROR_MESSAGE, Error, Time, error, future, message,
};
use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void};
use std::fmt;
use std::mem::MaybeUninit;
use std::panic::AssertUnwindSafe;
use std::ptr::{self, NonNull};
use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicPtr, AtomicU64, AtomicUsize,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};

/// Maximum channels in one direction (matches the mixer patch limit).
pub const MAX_CHANNELS: usize = 64;

/// Number of independent callback slots. One ASIO device runs at a time in production; extra
/// slots allow parallel tests and a clean handover if a buggy driver's `stop` hangs.
const SLOTS: usize = 16;

pub type Handler = Box<dyn FnMut(&[ChannelIn<'_>], &mut [ChannelOut<'_>], usize, f64) + Send>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsioError {
    pub code: Option<Error>,
    pub text: String,
}

impl AsioError {
    fn msg(text: impl Into<String>) -> Self {
        Self {
            code: None,
            text: text.into(),
        }
    }

    fn code(op: &str, code: Error) -> Self {
        Self {
            code: Some(code),
            text: format!("{op} failed (ASIO error {code})"),
        }
    }
}

impl fmt::Display for AsioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for AsioError {}

/// Events reported by the driver's callbacks since the last check.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Events {
    pub reset_requested: bool,
    pub latencies_changed: bool,
    pub rate_changed: Option<f64>,
    pub buffer_size_changed: Option<i32>,
    pub resyncs: u64,
    pub overloads: u64,
    pub callbacks: u64,
    pub panicked: bool,
}

struct ChannelBuffers {
    sample: Sample,
    ptrs: [*mut u8; 2],
}

// SAFETY: only accessed by the single active callback under `in_audio`, and read-only after
// `create_buffers` until `dispose_buffers`.
unsafe impl Send for ChannelBuffers {}
unsafe impl Sync for ChannelBuffers {}

struct SlotRuntime {
    driver: NonNull<Asio>,
    frames: usize,
    in_ch: Vec<ChannelBuffers>,
    out_ch: Vec<ChannelBuffers>,
    beat: UnsafeCell<Beat>,
    handler: UnsafeCell<Handler>,
    accepting: AtomicBool,
    in_audio: AtomicBool,
    active_half: AtomicI32,
    panicked: AtomicBool,
    reset_requested: AtomicBool,
    resync_requested: AtomicBool,
    latencies_changed: AtomicBool,
    rate_dirty: AtomicBool,
    rate_bits: AtomicU64,
    buffer_size_dirty: AtomicBool,
    buffer_size: AtomicI32,
    resyncs: AtomicU64,
    overloads: AtomicU64,
    callbacks: AtomicU64,
}

// SAFETY: `driver` is only used on the `buffer_switch` thread for `output_ready` (permitted by
// ASIO), and `beat` + `handler` are exclusively accessed under `in_audio`.
unsafe impl Send for SlotRuntime {}
unsafe impl Sync for SlotRuntime {}

impl SlotRuntime {
    fn zero_outputs(&self, half: usize) {
        for ch in &self.out_ch {
            let len = self.frames * ch.sample.bytes();
            // SAFETY: `create_buffers` gave a non-null buffer of `frames * sample.bytes()` bytes
            // for each half, valid until `dispose_buffers` after `stop` and `in_flight == 0`.
            unsafe { std::slice::from_raw_parts_mut(ch.ptrs[half], len) }.fill(0);
        }
    }
}

struct StaticSlot {
    claimed: AtomicBool,
    active: AtomicPtr<SlotRuntime>,
    in_flight: AtomicUsize,
    callbacks: Callbacks,
}

impl StaticSlot {
    const fn new(callbacks: Callbacks) -> Self {
        Self {
            claimed: AtomicBool::new(false),
            active: AtomicPtr::new(ptr::null_mut()),
            in_flight: AtomicUsize::new(0),
            callbacks,
        }
    }
}

struct InFlightGuard<'a>(&'a AtomicUsize);
impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Release);
    }
}

struct InAudioGuard<'a>(&'a AtomicBool, &'a AtomicI32);
impl Drop for InAudioGuard<'_> {
    fn drop(&mut self) {
        self.1.store(-1, Release);
        self.0.store(false, Release);
    }
}

fn on_buffer_switch(slot: usize, half: i32, _direct_process: Bool) {
    let s = &STATIC_SLOTS[slot];
    s.in_flight.fetch_add(1, Acquire);
    let _flight = InFlightGuard(&s.in_flight);
    let ptr = s.active.load(Acquire);
    if ptr.is_null() {
        return;
    }
    let Ok(half) = usize::try_from(half) else {
        return;
    };
    if half >= 2 {
        return;
    }
    // SAFETY: `active` stays valid until `stop` sets it null AND `in_flight == 0`.
    let rt = unsafe { &*ptr };

    // Guard against recursive / concurrent re-entry into `buffer_switch`.
    if rt.in_audio.compare_exchange(false, true, AcqRel, Acquire).is_err() {
        if rt.active_half.load(Acquire) != half as i32 {
            rt.zero_outputs(half);
        }
        return;
    }
    let _audio = InAudioGuard(&rt.in_audio, &rt.active_half);

    if !rt.accepting.load(Acquire) {
        rt.zero_outputs(half);
        return;
    }
    rt.active_half.store(half as i32, Release);

    flush_denormals();

    // SAFETY: `in_audio` guarantees exclusive access to `beat` and `handler`.
    let beat = unsafe { &mut *rt.beat.get() };
    if rt.resync_requested.swap(false, AcqRel) {
        beat.restart();
    }
    let time = beat.block(now());

    let mut ins = [const { MaybeUninit::<ChannelIn<'_>>::uninit() }; MAX_CHANNELS];
    let mut outs = [const { MaybeUninit::<ChannelOut<'_>>::uninit() }; MAX_CHANNELS];
    let n_in = rt.in_ch.len();
    let n_out = rt.out_ch.len();

    for (dst, ch) in ins[..n_in].iter_mut().zip(&rt.in_ch) {
        let len = rt.frames * ch.sample.bytes();
        // SAFETY: `create_buffers` populated `ptrs[half]` for `len` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(ch.ptrs[half], len) };
        dst.write(ChannelIn {
            sample: ch.sample,
            bytes,
        });
    }
    for (dst, ch) in outs[..n_out].iter_mut().zip(&rt.out_ch) {
        let len = rt.frames * ch.sample.bytes();
        // SAFETY: `create_buffers` populated `ptrs[half]` for `len` bytes; each channel has its
        // own buffer and `in_audio` guarantees no concurrent access.
        let bytes = unsafe { std::slice::from_raw_parts_mut(ch.ptrs[half], len) };
        dst.write(ChannelOut {
            sample: ch.sample,
            bytes,
        });
    }

    // SAFETY: all `0..n_in` and `0..n_out` elements were initialized above.
    let in_slice = unsafe { std::slice::from_raw_parts(ins.as_ptr().cast::<ChannelIn<'_>>(), n_in) };
    let out_slice = unsafe { std::slice::from_raw_parts_mut(outs.as_mut_ptr().cast::<ChannelOut<'_>>(), n_out) };

    let handler = unsafe { &mut *rt.handler.get() };
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        handler(in_slice, out_slice, rt.frames, time);
    }));
    if result.is_err() {
        rt.panicked.store(true, Release);
        rt.accepting.store(false, Release);
        rt.zero_outputs(half);
    }

    rt.callbacks.fetch_add(1, Relaxed);

    if n_out > 0 {
        // SAFETY: `output_ready` is explicitly callable from `buffer_switch` on a live driver.
        unsafe {
            let v = &*rt.driver.as_ref().vtable;
            let _ = (v.output_ready)(rt.driver.as_ptr());
        }
    }
}

fn on_sample_rate_did_change(slot: usize, rate: f64) {
    let s = &STATIC_SLOTS[slot];
    s.in_flight.fetch_add(1, Acquire);
    let _flight = InFlightGuard(&s.in_flight);
    let ptr = s.active.load(Acquire);
    if ptr.is_null() {
        return;
    }
    // SAFETY: `active` stays valid while `in_flight > 0`.
    let rt = unsafe { &*ptr };
    rt.rate_bits.store(rate.to_bits(), Relaxed);
    rt.rate_dirty.store(true, Release);
}

fn on_message(slot: usize, selector: i32, value: i32, _msg: *mut c_void, opt: *mut f64) -> i32 {
    if selector == message::SELECTOR_SUPPORTED {
        return i32::from(matches!(
            value,
            message::SELECTOR_SUPPORTED
                | message::ENGINE_VERSION
                | message::RESET_REQUEST
                | message::BUFFER_SIZE_CHANGE
                | message::RESYNC_REQUEST
                | message::LATENCIES_CHANGED
                | message::SUPPORTS_TIME_INFO
                | message::OVERLOAD
        ));
    }
    if selector == message::ENGINE_VERSION || selector == message::SUPPORTS_TIME_INFO {
        return if selector == message::ENGINE_VERSION { 2 } else { 1 };
    }

    let s = &STATIC_SLOTS[slot];
    s.in_flight.fetch_add(1, Acquire);
    let _flight = InFlightGuard(&s.in_flight);
    let ptr = s.active.load(Acquire);
    if ptr.is_null() {
        return 0;
    }
    // SAFETY: `active` stays valid while `in_flight > 0`.
    let rt = unsafe { &*ptr };

    match selector {
        message::RESET_REQUEST => {
            rt.reset_requested.store(true, Release);
            1
        }
        message::BUFFER_SIZE_CHANGE => {
            rt.buffer_size.store(value, Relaxed);
            rt.buffer_size_dirty.store(true, Release);
            // ASIO may pass an updated sample rate in `opt`.
            if !opt.is_null() {
                // SAFETY: ASIO passes a valid `f64` pointer when non-null for BUFFER_SIZE_CHANGE.
                let r = unsafe { *opt };
                if r.is_finite() && r > 0.0 {
                    rt.rate_bits.store(r.to_bits(), Relaxed);
                    rt.rate_dirty.store(true, Release);
                }
            }
            1
        }
        message::RESYNC_REQUEST => {
            rt.resync_requested.store(true, Release);
            rt.resyncs.fetch_add(1, Relaxed);
            1
        }
        message::LATENCIES_CHANGED => {
            rt.latencies_changed.store(true, Release);
            1
        }
        message::OVERLOAD => {
            rt.overloads.fetch_add(1, Relaxed);
            1
        }
        _ => 0,
    }
}

fn on_buffer_switch_time_info(slot: usize, time: *mut Time, half: i32, direct_process: Bool) -> *mut Time {
    on_buffer_switch(slot, half, direct_process);
    time
}

macro_rules! slot_entry {
    ($idx:expr) => {{
        unsafe extern "C" fn buffer_switch(half: i32, direct: Bool) {
            on_buffer_switch($idx, half, direct);
        }
        unsafe extern "C" fn sample_rate_did_change(rate: f64) {
            on_sample_rate_did_change($idx, rate);
        }
        unsafe extern "C" fn msg(selector: i32, value: i32, data: *mut c_void, opt: *mut f64) -> i32 {
            on_message($idx, selector, value, data, opt)
        }
        unsafe extern "C" fn buffer_switch_time_info(time: *mut Time, half: i32, direct: Bool) -> *mut Time {
            on_buffer_switch_time_info($idx, time, half, direct)
        }
        StaticSlot::new(Callbacks {
            buffer_switch,
            sample_rate_did_change,
            message: msg,
            buffer_switch_time_info,
        })
    }};
}

static STATIC_SLOTS: [StaticSlot; SLOTS] = [
    slot_entry!(0),
    slot_entry!(1),
    slot_entry!(2),
    slot_entry!(3),
    slot_entry!(4),
    slot_entry!(5),
    slot_entry!(6),
    slot_entry!(7),
    slot_entry!(8),
    slot_entry!(9),
    slot_entry!(10),
    slot_entry!(11),
    slot_entry!(12),
    slot_entry!(13),
    slot_entry!(14),
    slot_entry!(15),
];

fn claim_slot() -> Option<usize> {
    (0..SLOTS).find(|&i| {
        STATIC_SLOTS[i]
            .claimed
            .compare_exchange(false, true, AcqRel, Acquire)
            .is_ok()
    })
}

fn c_str_bytes(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// An opened ASIO session owning a COM `Asio` driver pointer and its prepared buffers.
///
/// Not `Send`: ASIO drivers require control calls on the thread that created the COM object.
pub struct Session {
    slot: usize,
    driver: NonNull<Asio>,
    driver_name: String,
    rate: f64,
    frames: usize,
    latencies: (i32, i32),
    in_formats: Vec<Sample>,
    out_formats: Vec<Sample>,
    in_ptrs: Vec<[*mut u8; 2]>,
    out_ptrs: Vec<[*mut u8; 2]>,
    buffers_created: bool,
    runtime: Option<Box<SlotRuntime>>,
}

impl Session {
    /// Initializes `driver`, selects sample rate and buffer size, and creates the ASIO buffers.
    ///
    /// # Safety
    /// `driver` must be a valid COM pointer to an `Asio` driver created on this thread, with an
    /// owned reference count (transferred to `Session`, which calls `release` on drop).
    pub unsafe fn open(
        driver: NonNull<Asio>,
        hwnd: *mut c_void,
        want_rate: Option<f64>,
        want_frames: Option<u32>,
    ) -> Result<Self, AsioError> {
        let Some(slot) = claim_slot() else {
            // SAFETY: caller transferred an owned reference; release it on early failure.
            unsafe {
                let v = &*driver.as_ref().vtable;
                (v.release)(driver.as_ptr());
            }
            return Err(AsioError::msg("All ASIO callback slots are in use."));
        };

        // Construct `Session` immediately so `Drop` releases `driver` and frees `slot` on any error.
        let mut s = Self {
            slot,
            driver,
            driver_name: String::new(),
            rate: 0.0,
            frames: 0,
            latencies: (0, 0),
            in_formats: Vec::new(),
            out_formats: Vec::new(),
            in_ptrs: Vec::new(),
            out_ptrs: Vec::new(),
            buffers_created: false,
            runtime: None,
        };
        s.setup(hwnd, want_rate, want_frames)?;
        Ok(s)
    }

    fn vtable(&self) -> &echoline_asio_abi::Vtable {
        // SAFETY: `self.driver` is valid until `Drop`.
        unsafe { &*self.driver.as_ref().vtable }
    }

    fn driver_error(&self) -> String {
        let mut buf = [0 as c_char; ERROR_MESSAGE];
        // SAFETY: `buf` is valid for `ERROR_MESSAGE` bytes.
        unsafe { (self.vtable().get_error_message)(self.driver.as_ptr(), buf.as_mut_ptr()) };
        c_str_bytes(&buf)
    }

    fn setup(&mut self, hwnd: *mut c_void, want_rate: Option<f64>, want_frames: Option<u32>) -> Result<(), AsioError> {
        let d = self.driver.as_ptr();
        // SAFETY: `d` is valid on the owning thread and its vtable outlives the driver.
        let v = unsafe { &*self.driver.as_ref().vtable };

        // SAFETY: `d` is valid on the owning thread for the remaining setup calls.
        let ok = unsafe { (v.init)(d, hwnd) };
        if ok == 0 {
            let msg = self.driver_error();
            return Err(AsioError::msg(if msg.is_empty() {
                "ASIO init failed.".into()
            } else {
                format!("ASIO init failed: {msg}")
            }));
        }

        let mut name_buf = [0 as c_char; DRIVER_NAME];
        unsafe { (v.get_driver_name)(d, name_buf.as_mut_ptr()) };
        self.driver_name = c_str_bytes(&name_buf);

        let (mut in_ch, mut out_ch) = (0i32, 0i32);
        let err = unsafe { (v.get_channels)(d, &mut in_ch, &mut out_ch) };
        if err != error::OK {
            return Err(AsioError::code("getChannels", err));
        }
        if in_ch < 0 || out_ch < 0 {
            return Err(AsioError::msg("Driver reported negative channel counts."));
        }
        let n_in = (in_ch as usize).min(MAX_CHANNELS);
        let n_out = (out_ch as usize).min(MAX_CHANNELS);

        if let Some(rate) = want_rate {
            let err = unsafe { (v.can_sample_rate)(d, rate) };
            if err != error::OK {
                return Err(AsioError::code("canSampleRate", err));
            }
            let err = unsafe { (v.set_sample_rate)(d, rate) };
            if err != error::OK {
                return Err(AsioError::code("setSampleRate", err));
            }
        }

        let mut rate = 0.0f64;
        let err = unsafe { (v.get_sample_rate)(d, &mut rate) };
        if err != error::OK {
            return Err(AsioError::code("getSampleRate", err));
        }
        if !rate.is_finite() || rate <= 0.0 {
            return Err(AsioError::msg(format!("Driver reported invalid sample rate {rate}.")));
        }
        self.rate = rate;

        let (mut min, mut max, mut preferred, mut granularity) = (0, 0, 0, 0);
        let err = unsafe { (v.get_buffer_size)(d, &mut min, &mut max, &mut preferred, &mut granularity) };
        if err != error::OK {
            return Err(AsioError::code("getBufferSize", err));
        }
        let sizes = Sizes {
            min,
            max,
            preferred,
            granularity,
        };
        let frames = sizes
            .choose(want_frames)
            .ok_or_else(|| AsioError::msg("Driver reported invalid buffer sizes."))?;
        self.frames = frames as usize;

        let mut infos = Vec::with_capacity(n_in + n_out);
        for (is_input, count) in [(1, n_in), (0, n_out)] {
            for ch in 0..count {
                let mut info = ChannelInfo {
                    channel: ch as i32,
                    is_input,
                    is_active: 0,
                    group: 0,
                    sample_type: 0,
                    name: [0; 32],
                };
                let err = unsafe { (v.get_channel_info)(d, &mut info) };
                if err != error::OK {
                    return Err(AsioError::code("getChannelInfo", err));
                }
                let fmt = sample(info.sample_type).ok_or_else(|| {
                    AsioError::msg(format!(
                        "Unsupported ASIO sample type {} on channel {ch}.",
                        info.sample_type
                    ))
                })?;
                if is_input != 0 {
                    self.in_formats.push(fmt);
                } else {
                    self.out_formats.push(fmt);
                }
                infos.push(BufferInfo {
                    is_input,
                    channel: ch as i32,
                    buffers: [ptr::null_mut(); 2],
                });
            }
        }

        let err = unsafe {
            (v.create_buffers)(
                d,
                infos.as_mut_ptr(),
                infos.len() as i32,
                frames,
                &raw const STATIC_SLOTS[self.slot].callbacks,
            )
        };
        if err != error::OK {
            return Err(AsioError::code("createBuffers", err));
        }
        self.buffers_created = true;

        for info in &infos {
            if info.buffers[0].is_null() || info.buffers[1].is_null() {
                return Err(AsioError::msg("Driver returned null buffer pointers."));
            }
            let pair = [info.buffers[0].cast::<u8>(), info.buffers[1].cast::<u8>()];
            if info.is_input != 0 {
                self.in_ptrs.push(pair);
            } else {
                self.out_ptrs.push(pair);
            }
        }

        let (mut in_lat, mut out_lat) = (0, 0);
        if unsafe { (v.get_latencies)(d, &mut in_lat, &mut out_lat) } == error::OK {
            self.latencies = (in_lat, out_lat);
        }
        let _ = unsafe { (v.future)(d, future::CAN_TIME_INFO, ptr::null_mut()) };
        Ok(())
    }

    pub fn driver_name(&self) -> &str {
        &self.driver_name
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn latencies(&self) -> (i32, i32) {
        self.latencies
    }

    pub fn input_formats(&self) -> &[Sample] {
        &self.in_formats
    }

    pub fn output_formats(&self) -> &[Sample] {
        &self.out_formats
    }

    /// Starts audio callbacks. Arms the slot before `driver.start` so callbacks arriving before
    /// `start` returns are handled.
    pub fn start(&mut self, handler: Handler) -> Result<(), AsioError> {
        if self.runtime.is_some() {
            return Err(AsioError::msg("ASIO session is already running."));
        }
        let in_ch = self
            .in_formats
            .iter()
            .zip(&self.in_ptrs)
            .map(|(&sample, &ptrs)| ChannelBuffers { sample, ptrs })
            .collect();
        let out_ch = self
            .out_formats
            .iter()
            .zip(&self.out_ptrs)
            .map(|(&sample, &ptrs)| ChannelBuffers { sample, ptrs })
            .collect();
        let mut rt = Box::new(SlotRuntime {
            driver: self.driver,
            frames: self.frames,
            in_ch,
            out_ch,
            beat: UnsafeCell::new(Beat::new(self.frames, self.rate)),
            handler: UnsafeCell::new(handler),
            accepting: AtomicBool::new(true),
            in_audio: AtomicBool::new(false),
            active_half: AtomicI32::new(-1),
            panicked: AtomicBool::new(false),
            reset_requested: AtomicBool::new(false),
            resync_requested: AtomicBool::new(false),
            latencies_changed: AtomicBool::new(false),
            rate_dirty: AtomicBool::new(false),
            rate_bits: AtomicU64::new(0),
            buffer_size_dirty: AtomicBool::new(false),
            buffer_size: AtomicI32::new(0),
            resyncs: AtomicU64::new(0),
            overloads: AtomicU64::new(0),
            callbacks: AtomicU64::new(0),
        });
        let ptr: *mut SlotRuntime = &mut *rt;
        self.runtime = Some(rt);
        STATIC_SLOTS[self.slot].active.store(ptr, Release);

        // SAFETY: `self.driver` is valid and buffers + callbacks are prepared.
        let err = unsafe { (self.vtable().start)(self.driver.as_ptr()) };
        if err != error::OK {
            self.disarm();
            return Err(AsioError::code("start", err));
        }
        Ok(())
    }

    fn disarm(&mut self) {
        STATIC_SLOTS[self.slot].active.store(ptr::null_mut(), Release);
        while STATIC_SLOTS[self.slot].in_flight.load(Acquire) != 0 {
            std::thread::yield_now();
        }
        self.runtime = None;
    }

    /// Stops audio callbacks. Any callback firing during `driver.stop` outputs silence.
    pub fn stop(&mut self) {
        if let Some(rt) = &self.runtime {
            rt.accepting.store(false, Release);
            // SAFETY: `self.driver` is live on the owning thread.
            let _ = unsafe { (self.vtable().stop)(self.driver.as_ptr()) };
            self.disarm();
        }
    }

    /// Reads and resets pending callback events since the last call.
    pub fn events(&self) -> Events {
        let Some(rt) = &self.runtime else {
            return Events::default();
        };
        let rate_changed = rt
            .rate_dirty
            .swap(false, AcqRel)
            .then(|| f64::from_bits(rt.rate_bits.load(Relaxed)));
        let buffer_size_changed = rt
            .buffer_size_dirty
            .swap(false, AcqRel)
            .then(|| rt.buffer_size.load(Relaxed));
        Events {
            reset_requested: rt.reset_requested.swap(false, AcqRel),
            latencies_changed: rt.latencies_changed.swap(false, AcqRel),
            rate_changed,
            buffer_size_changed,
            resyncs: rt.resyncs.load(Relaxed),
            overloads: rt.overloads.load(Relaxed),
            callbacks: rt.callbacks.load(Relaxed),
            panicked: rt.panicked.load(Acquire),
        }
    }

    pub fn control_panel(&self) -> Result<(), AsioError> {
        // SAFETY: `self.driver` is live on the owning thread.
        let err = unsafe { (self.vtable().control_panel)(self.driver.as_ptr()) };
        if err == error::OK || err == error::SUCCESS {
            Ok(())
        } else {
            Err(AsioError::code("controlPanel", err))
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
        // SAFETY: `self.driver` is live on the owning thread; `stop` and `disarm` finished.
        unsafe {
            let v = self.vtable();
            if self.buffers_created {
                let _ = (v.dispose_buffers)(self.driver.as_ptr());
            }
            let _ = (v.release)(self.driver.as_ptr());
        }
        STATIC_SLOTS[self.slot].claimed.store(false, Release);
    }
}
