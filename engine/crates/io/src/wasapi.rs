//! Windows sound devices, event-driven: Windows wakes the audio thread once per period.
//!
//! Every function here must run on a thread that called [`AudioThread::enter`] or [`com`] first.

use crate::format::{Format, Sample, decode, encode};
use crate::time::flush_denormals;
use echoline_dsp::{CHANNELS, Frame};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::core::{Error, GUID, HSTRING, Interface, PCWSTR, Result, w};

const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
/// Audio formats are at most this long: longer packets are handled in pieces.
const PIECE: usize = 1024;

/// COM for this thread, until it is dropped.
pub struct Com(());

pub fn com() -> Result<Com> {
    // SAFETY: balanced by CoUninitialize in Drop, on the same thread (Com is not Send).
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    Ok(Com(()))
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: see `com`.
        unsafe { CoUninitialize() }
    }
}

/// COM, the Windows "Pro Audio" priority and fast handling of tiny numbers for this thread.
pub struct AudioThread {
    priority: Option<HANDLE>,
    _com: Com,
}

impl AudioThread {
    pub fn enter() -> Result<Self> {
        let com = com()?;
        flush_denormals();
        let mut task = 0;
        // SAFETY: the name is a constant string and `task` outlives the call. Without the priority
        // (the service is off) audio still runs, only less safe from dropouts.
        let priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok();
        Ok(Self { priority, _com: com })
    }
}

impl Drop for AudioThread {
    fn drop(&mut self) {
        if let Some(h) = self.priority {
            // SAFETY: the handle came from AvSetMmThreadCharacteristicsW on this thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(h) };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub direction: Direction,
    pub default: bool,
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialized on this thread (module rule).
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn id_of(d: &IMMDevice) -> Result<String> {
    // SAFETY: GetId returns a string that we must free with CoTaskMemFree, after the copy.
    unsafe {
        let p = d.GetId()?;
        let s = String::from_utf16_lossy(p.as_wide());
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s)
    }
}

fn name_of(d: &IMMDevice) -> Result<String> {
    let key: *const PROPERTYKEY = &PKEY_Device_FriendlyName;
    // SAFETY: the property store and the value live until the end of the block; the value frees itself.
    unsafe { Ok(d.OpenPropertyStore(STGM_READ)?.GetValue(key)?.to_string()) }
}

/// All devices that are present and enabled.
pub fn list() -> Result<Vec<DeviceInfo>> {
    let e = enumerator()?;
    let mut all = Vec::new();
    for (direction, flow) in [(Direction::Input, eCapture), (Direction::Output, eRender)] {
        // SAFETY: plain COM calls on live objects.
        unsafe {
            let default = e.GetDefaultAudioEndpoint(flow, eConsole).and_then(|d| id_of(&d)).ok();
            let c = e.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            for i in 0..c.GetCount()? {
                // A device can go away while we read it.
                let Ok(d) = c.Item(i) else { continue };
                let Ok(id) = id_of(&d) else { continue };
                let name = name_of(&d).unwrap_or_else(|_| id.clone());
                all.push(DeviceInfo {
                    default: Some(&id) == default.as_ref(),
                    id,
                    name,
                    direction,
                });
            }
        }
    }
    Ok(all)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// Wanted period in ms. `None` = as short as the device allows.
    pub period_ms: Option<f32>,
    /// Only this program can use the device, with the least delay.
    pub exclusive: bool,
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What both directions share.
struct Stream {
    client: IAudioClient,
    event: Event,
    format: Format,
    /// Frames per wake-up.
    period: usize,
    buffer: usize,
    exclusive: bool,
    work: Vec<Frame>,
}

/// Reads a Windows format description.
///
/// # Safety
/// `p` must point to a complete WAVEFORMATEX, including the extra bytes that `cbSize` announces.
unsafe fn parse(p: *const WAVEFORMATEX) -> Option<Format> {
    // SAFETY: by contract. The structures are packed, so the fields are copied out.
    unsafe {
        let f = std::ptr::read_unaligned(p);
        let (tag, bits, channels, rate) = (u32::from(f.wFormatTag), f.wBitsPerSample, f.nChannels, f.nSamplesPerSec);
        let float = if tag == WAVE_FORMAT_EXTENSIBLE && f.cbSize >= 22 {
            let sub = std::ptr::read_unaligned(p as *const WAVEFORMATEXTENSIBLE).SubFormat;
            if sub == SUBTYPE_FLOAT {
                true
            } else if sub == SUBTYPE_PCM {
                false
            } else {
                return None;
            }
        } else if tag == WAVE_FORMAT_IEEE_FLOAT {
            true
        } else if tag == WAVE_FORMAT_PCM {
            false
        } else {
            return None;
        };
        let sample = match (float, bits) {
            (true, 32) => Sample::Float32,
            (false, 16) => Sample::Int16,
            (false, 24) => Sample::Int24,
            (false, 32) => Sample::Int32,
            _ => return None,
        };
        (channels > 0 && rate > 0).then_some(Format {
            sample,
            channels: channels.into(),
            rate,
        })
    }
}

fn describe(f: &Format, valid_bits: u16, mask: u32) -> WAVEFORMATEXTENSIBLE {
    let bits = f.sample.bytes() as u16 * 8;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: f.channels as u16,
            nSamplesPerSec: f.rate,
            nAvgBytesPerSec: f.rate * f.frame_bytes() as u32,
            nBlockAlign: f.frame_bytes() as u16,
            wBitsPerSample: bits,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: valid_bits,
        },
        dwChannelMask: mask,
        SubFormat: if f.sample == Sample::Float32 {
            SUBTYPE_FLOAT
        } else {
            SUBTYPE_PCM
        },
    }
}

/// The speaker positions that go with a channel count.
fn mask(channels: usize) -> u32 {
    match channels {
        1 => 0x4,
        2 => 0x3,
        4 => 0x33,
        6 => 0x3F,
        8 => 0x63F,
        _ => 0,
    }
}

impl Stream {
    fn open(id: &str, o: &Options) -> Result<Self> {
        // SAFETY: COM calls on live objects; the pointers are to local variables that outlive the
        // calls, and the mix format is freed exactly once.
        unsafe {
            let device = enumerator()?.GetDevice(&HSTRING::from(id))?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = client.GetMixFormat()?;
            let parsed = parse(mix);
            let opened = match parsed {
                None => Err(Error::from(AUDCLNT_E_UNSUPPORTED_FORMAT)),
                Some(f) if o.exclusive => Self::exclusive(&device, client, f, o),
                Some(f) => Self::shared(client, mix, f, o).map(|(c, p)| (c, f, p)),
            };
            CoTaskMemFree(Some(mix as *const _));
            let (client, format, period) = opened?;
            let event = Event(CreateEventW(None, false, false, PCWSTR::null())?);
            client.SetEventHandle(event.0)?;
            let buffer = client.GetBufferSize()? as usize;
            let period = if period == 0 { buffer } else { period };
            Ok(Self {
                client,
                event,
                format,
                period,
                buffer,
                exclusive: o.exclusive,
                work: vec![[0.0; CHANNELS]; PIECE],
            })
        }
    }

    /// Shared mode: the smallest period the driver offers (IAudioClient3), else the normal one.
    unsafe fn shared(
        client: IAudioClient,
        mix: *const WAVEFORMATEX,
        f: Format,
        o: &Options,
    ) -> Result<(IAudioClient, usize)> {
        let wanted = |ms: f32| (ms * 0.001 * f.rate as f32).round() as u32;
        // SAFETY: as in `open`.
        unsafe {
            if let Ok(c3) = client.cast::<IAudioClient3>() {
                let (mut normal, mut step, mut min, mut max) = (0, 0, 0, 0);
                if c3
                    .GetSharedModeEnginePeriod(mix, &mut normal, &mut step, &mut min, &mut max)
                    .is_ok()
                    && step > 0
                {
                    let want = o.period_ms.map_or(min, wanted).clamp(min, max);
                    let period = want.div_ceil(step) * step;
                    let r =
                        c3.InitializeSharedAudioStream(AUDCLNT_STREAMFLAGS_EVENTCALLBACK, period.min(max), mix, None);
                    if r.is_ok() {
                        return Ok((client, period.min(max) as usize));
                    }
                }
            }
            let mut normal = 0i64;
            client.GetDevicePeriod(Some(&mut normal), None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                0,
                0,
                mix,
                None,
            )?;
            Ok((client, (normal as f64 * 1e-7 * f64::from(f.rate)).round() as usize))
        }
    }

    unsafe fn exclusive(
        device: &IMMDevice,
        client: IAudioClient,
        mix: Format,
        o: &Options,
    ) -> Result<(IAudioClient, Format, usize)> {
        // The device's own rate and channels, best sample format first.
        let choices = [
            (Sample::Float32, 32),
            (Sample::Int32, 24),
            (Sample::Int32, 32),
            (Sample::Int24, 24),
            (Sample::Int16, 16),
        ];
        // SAFETY: as in `open`.
        unsafe {
            let found = choices.into_iter().find_map(|(sample, valid)| {
                let f = Format { sample, ..mix };
                let d = describe(&f, valid, mask(f.channels));
                let ok = client
                    .IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &d.Format, None)
                    .is_ok();
                ok.then_some((f, d))
            });
            let (f, d) = found.ok_or(Error::from(AUDCLNT_E_UNSUPPORTED_FORMAT))?;
            let mut min = 0i64;
            client.GetDevicePeriod(None, Some(&mut min))?;
            let period = o.period_ms.map_or(min, |ms| (f64::from(ms) * 10_000.0) as i64).max(min);
            let start = |c: &IAudioClient, period: i64| {
                c.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    period,
                    period,
                    &d.Format,
                    None,
                )
            };
            match start(&client, period) {
                Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    // The device wants whole blocks: ask how many frames, and try again with that.
                    let frames = f64::from(client.GetBufferSize()?);
                    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                    start(&client, (frames * 1e7 / f64::from(f.rate) + 0.5) as i64)?;
                    Ok((client, f, 0))
                }
                r => r.map(|()| (client, f, 0)),
            }
        }
    }

    /// Waits for the next period. False when none came in 200 ms.
    fn wait(&self) -> bool {
        // SAFETY: we own the event.
        unsafe { WaitForSingleObject(self.event.0, 200) == WAIT_OBJECT_0 }
    }
}

/// A playback device.
pub struct Output {
    s: Stream,
    render: IAudioRenderClient,
    clock: IAudioClock,
    clock_rate: f64,
    written: u64,
    /// Times the device played everything it had before we came.
    pub underruns: u64,
}

impl Output {
    pub fn open(id: &str, o: &Options) -> Result<Self> {
        let s = Stream::open(id, o)?;
        // SAFETY: the client is initialized for playback.
        unsafe {
            let render = s.client.GetService()?;
            let clock: IAudioClock = s.client.GetService()?;
            let clock_rate = clock.GetFrequency()? as f64;
            Ok(Self {
                s,
                render,
                clock,
                clock_rate,
                written: 0,
                underruns: 0,
            })
        }
    }

    pub fn format(&self) -> Format {
        self.s.format
    }
    /// Frames per wake-up.
    pub fn period(&self) -> usize {
        self.s.period
    }
    /// Frames that wait in the device's buffer, at most.
    pub fn buffer(&self) -> usize {
        self.s.buffer
    }

    pub fn start(&mut self) -> Result<()> {
        // SAFETY: plain COM calls. The buffer starts with silence, so the first wake-up is not late.
        unsafe {
            let n = self.s.buffer as u32;
            self.render.GetBuffer(n)?;
            self.render.ReleaseBuffer(n, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            self.written = u64::from(n);
            self.s.client.Start()
        }
    }

    /// Waits for one period and fills the free part of the buffer. `make` gets the frames and the
    /// time (see `time::now`) on the device's own clock. An error means that the device is gone.
    pub fn run_once(&mut self, make: &mut impl FnMut(&mut [Frame], f64)) -> Result<()> {
        if !self.s.wait() {
            // A device that disappeared sends no events; this call then fails.
            // SAFETY: plain COM call.
            unsafe { self.s.client.GetCurrentPadding()? };
            return Ok(());
        }
        let rate = f64::from(self.s.format.rate);
        // SAFETY: GetBuffer gives `n` frames of memory, valid until ReleaseBuffer.
        unsafe {
            let n = if self.s.exclusive {
                self.s.buffer
            } else {
                self.s.buffer - (self.s.client.GetCurrentPadding()? as usize).min(self.s.buffer)
            };
            if n == 0 {
                return Ok(());
            }
            let (mut at, mut qpc) = (0u64, 0u64);
            self.clock.GetPosition(&mut at, Some(&mut qpc))?;
            let played = at as f64 / self.clock_rate * rate;
            let waiting = self.written as f64 - played;
            if waiting <= 0.0 {
                self.underruns += 1;
            }
            // When the next frame would play, minus the constant length of the buffer: this is
            // "now" without the jitter of the wake-up.
            let mut time = qpc as f64 * 1e-7 + (waiting - self.s.buffer as f64) / rate;
            let p = self.render.GetBuffer(n as u32)?;
            let size = self.s.format.frame_bytes();
            let bytes = std::slice::from_raw_parts_mut(p, n * size);
            for part in bytes.chunks_mut(PIECE * size) {
                let frames = &mut self.s.work[..part.len() / size];
                make(frames, time);
                encode(&self.s.format, frames, part);
                time += frames.len() as f64 / rate;
            }
            self.render.ReleaseBuffer(n as u32, 0)?;
            self.written += n as u64;
        }
        Ok(())
    }
}

/// A recording device.
pub struct Input {
    s: Stream,
    capture: IAudioCaptureClient,
    first: bool,
    /// Times Windows reported a gap in the recording.
    pub gaps: u64,
}

impl Input {
    pub fn open(id: &str, o: &Options) -> Result<Self> {
        let s = Stream::open(id, o)?;
        // SAFETY: the client is initialized for recording.
        let capture = unsafe { s.client.GetService()? };
        Ok(Self {
            s,
            capture,
            first: true,
            gaps: 0,
        })
    }

    pub fn format(&self) -> Format {
        self.s.format
    }
    pub fn period(&self) -> usize {
        self.s.period
    }

    pub fn start(&mut self) -> Result<()> {
        // SAFETY: plain COM call.
        unsafe { self.s.client.Start() }
    }

    /// Waits for one period and hands over what arrived. `take` gets the frames and the time when
    /// the last of them was recorded.
    pub fn run_once(&mut self, take: &mut impl FnMut(&[Frame], f64)) -> Result<()> {
        if !self.s.wait() {
            // SAFETY: plain COM call; fails when the device is gone.
            unsafe { self.s.client.GetCurrentPadding()? };
            return Ok(());
        }
        let rate = f64::from(self.s.format.rate);
        let size = self.s.format.frame_bytes();
        // SAFETY: GetBuffer gives `n` frames of memory, valid until ReleaseBuffer.
        unsafe {
            loop {
                if !self.s.exclusive && self.capture.GetNextPacketSize()? == 0 {
                    return Ok(());
                }
                let (mut p, mut n, mut flags, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                self.capture
                    .GetBuffer(&mut p, &mut n, &mut flags, None, Some(&mut qpc))?;
                if n == 0 {
                    return Ok(());
                }
                if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 && !self.first {
                    self.gaps += 1;
                }
                self.first = false;
                let mut time = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 {
                    crate::time::now() - f64::from(n) / rate
                } else {
                    qpc as f64 * 1e-7
                };
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let bytes = std::slice::from_raw_parts(p, n as usize * size);
                for part in bytes.chunks(PIECE * size) {
                    let frames = &mut self.s.work[..part.len() / size];
                    if silent {
                        frames.fill([0.0; CHANNELS]);
                    } else {
                        decode(&self.s.format, part, frames);
                    }
                    time += frames.len() as f64 / rate;
                    take(frames, time);
                }
                self.capture.ReleaseBuffer(n)?;
                if self.s.exclusive {
                    return Ok(());
                }
            }
        }
    }
}
