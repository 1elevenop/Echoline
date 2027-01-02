//! Lock-free shared-memory link between `echoline-engine` and one virtual ASIO client.
//!
//! Both sides follow A1's clock (or the internal clock). The engine writes `B1..B3` into
//! `to_daw` and wakes the DAW when `daw_block` frames are ready; the DAW processes and writes
//! back into `from_daw`, which feeds `Strip[5..7]`. Neither side ever allocates, locks, or waits
//! on the audio path.

use echoline_dsp::{CHANNELS, Frame};
use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

pub const SHM_MAGIC: u32 = 0x4543_4841; // "ECHA"
pub const SHM_VERSION: u32 = 3;
/// Ring capacity in frames (power of 2). Covers up to >2048 engine blocks + 2048 DAW blocks.
pub const CAP: usize = 16384;
const MASK: usize = CAP - 1;
pub const MAX_CLIENTS_PER_DEVICE: usize = 4;
pub const VIRTUAL_DEVICES: usize = 3;
pub const VIRTUAL_SLOTS: usize = VIRTUAL_DEVICES * MAX_CLIENTS_PER_DEVICE;
pub const VIRTUAL_CHANNELS: usize = CHANNELS;
/// The insert device is device index 3: 34 channels, one program.
pub const INSERT_DEVICE: usize = VIRTUAL_DEVICES;
pub const INSERT_CHANNELS: usize = 34;
/// The 34 insert channels travel in lanes of 8 channels over the same shared-memory ring.
pub const INSERT_LANES: usize = INSERT_CHANNELS.div_ceil(VIRTUAL_CHANNELS);
/// All client slots: 12 virtual-device slots, then 5 insert lanes.
pub const SLOTS: usize = VIRTUAL_SLOTS + INSERT_LANES;

/// Maps an insert channel (0..34) to a mixer strip and channel: 5 hardware strips
/// with 2 channels, then 3 virtual strips with 8 channels.
pub fn insert_channel(index: usize) -> Option<(usize, usize)> {
    if index >= INSERT_CHANNELS {
        None
    } else if index < 5 * 2 {
        Some((index / 2, index % 2))
    } else {
        Some((5 + (index - 10) / CHANNELS, (index - 10) % CHANNELS))
    }
}

pub mod slot_state {
    pub const FREE: u32 = 0;
    pub const CLAIMED: u32 = 1;
    pub const ACTIVE: u32 = 2;
    pub const RECLAIM: u32 = 3;
}

/// Computes the target fill level (in frames) for `from_daw` so neither side underruns with
/// unequal block sizes, uneven A1 blocks up to `max_engine_block`, and DAW processing up to
/// `max_load` (0.0..1.0) of each period.
pub fn target_delay(max_engine_block: usize, daw_block: usize, max_load: f64) -> usize {
    let e = max_engine_block.max(1);
    let d = daw_block.max(1);
    let load = max_load.clamp(0.0, 0.98);
    let compute = (d as f64 * load).ceil() as usize;
    (d + 2 * e + compute).min(CAP.saturating_sub(d.max(e) + 64))
}

#[repr(C)]
pub struct ShmRing {
    pub write_pos: AtomicU64,
    pub read_pos: AtomicU64,
    frames: [[AtomicU32; CHANNELS]; CAP],
}

impl Default for ShmRing {
    fn default() -> Self {
        Self {
            write_pos: AtomicU64::new(0),
            read_pos: AtomicU64::new(0),
            frames: [const { [const { AtomicU32::new(0) }; CHANNELS] }; CAP],
        }
    }
}

impl ShmRing {
    pub fn reset(&self) {
        self.read_pos.store(0, Release);
        self.write_pos.store(0, Release);
    }

    pub fn available(&self) -> usize {
        let w = self.write_pos.load(Acquire);
        let r = self.read_pos.load(Acquire);
        let avail = w.saturating_sub(r) as usize;
        avail.min(CAP)
    }

    pub fn free(&self) -> usize {
        CAP.saturating_sub(self.available())
    }

    /// Writes up to `src.len()` frames, dropping overflow if full. Returns frames written.
    pub fn write(&self, src: &[Frame]) -> usize {
        let w = self.write_pos.load(Relaxed);
        let r = self.read_pos.load(Acquire);
        let used = (w.saturating_sub(r) as usize).min(CAP);
        let space = CAP - used;
        let n = src.len().min(space);
        for (i, frame) in src[..n].iter().enumerate() {
            let idx = (w as usize + i) & MASK;
            for (sample, value) in self.frames[idx].iter().zip(frame) {
                sample.store(value.to_bits(), Relaxed);
            }
        }
        self.write_pos.store(w.wrapping_add(n as u64), Release);
        n
    }

    /// Reads `dst.len()` frames. Returns how many real frames were read (`dst` tail is zeroed if
    /// fewer were available). Sanitizes non-finite samples from untrusted clients.
    pub fn read(&self, dst: &mut [Frame]) -> usize {
        let r = self.read_pos.load(Relaxed);
        let w = self.write_pos.load(Acquire);
        let avail = (w.saturating_sub(r) as usize).min(CAP);
        let n = dst.len().min(avail);
        for (i, out) in dst[..n].iter_mut().enumerate() {
            let mut f = std::array::from_fn(|c| f32::from_bits(self.frames[(r as usize + i) & MASK][c].load(Relaxed)));
            for v in &mut f {
                if !v.is_finite() {
                    *v = 0.0;
                }
            }
            *out = f;
        }
        dst[n..].fill([0.0; CHANNELS]);
        self.read_pos.store(r.wrapping_add(n as u64), Release);
        n
    }

    /// Drops `n` oldest frames without reading them.
    pub fn skip(&self, n: usize) {
        let r = self.read_pos.load(Relaxed);
        let w = self.write_pos.load(Acquire);
        let avail = (w.saturating_sub(r) as usize).min(CAP);
        self.read_pos.store(r.wrapping_add(n.min(avail) as u64), Release);
    }
}

/// Shared memory layout for one DAW client slot on one virtual ASIO device.
#[repr(C)]
pub struct ClientShm {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    /// One of [`slot_state`].
    pub state: AtomicU32,
    pub rate: AtomicU32,
    pub engine_block: AtomicU32,
    pub daw_block: AtomicU32,
    /// Bumped by the engine when `rate` or `engine_block` changes, or on restart.
    pub generation: AtomicU64,
    pub lease: AtomicU64,
    /// Process ID of the connected DAW, used by the engine to detect killed processes.
    pub client_pid: AtomicU32,
    /// Heartbeat bumped by the DAW while open; used to detect frozen clients.
    pub client_seq: AtomicU64,
    pub engine_seq: AtomicU64,
    pub late_blocks: AtomicU64,
    pub delay_frames: AtomicU32,
    pub to_daw: ShmRing,
    pub from_daw: ShmRing,
}

impl Default for ClientShm {
    fn default() -> Self {
        Self {
            magic: AtomicU32::new(SHM_MAGIC),
            version: AtomicU32::new(SHM_VERSION),
            state: AtomicU32::new(slot_state::FREE),
            rate: AtomicU32::new(48000),
            engine_block: AtomicU32::new(480),
            daw_block: AtomicU32::new(0),
            generation: AtomicU64::new(0),
            lease: AtomicU64::new(0),
            client_pid: AtomicU32::new(0),
            client_seq: AtomicU64::new(0),
            engine_seq: AtomicU64::new(0),
            late_blocks: AtomicU64::new(0),
            delay_frames: AtomicU32::new(0),
            to_daw: ShmRing::default(),
            from_daw: ShmRing::default(),
        }
    }
}

/// Engine-side state for one client slot, tracking startup priming and late-block recovery.
pub struct EngineLink {
    armed: bool,
    target: usize,
    sent: u64,
    last_daw_block: usize,
    last_engine_max: usize,
}

impl Default for EngineLink {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineLink {
    pub fn new() -> Self {
        Self {
            armed: false,
            target: 0,
            sent: 0,
            last_daw_block: 0,
            last_engine_max: 0,
        }
    }

    pub fn reset(&mut self) {
        self.armed = false;
        self.target = 0;
        self.sent = 0;
        self.last_daw_block = 0;
        self.last_engine_max = 0;
    }

    pub fn delay_frames(&self) -> usize {
        self.target
    }

    fn prepare(&mut self, shm: &ClientShm, max_engine_block: usize) -> Option<usize> {
        match shm.state.load(Acquire) {
            slot_state::ACTIVE => {}
            slot_state::RECLAIM => {
                self.reset();
                shm.daw_block.store(0, Relaxed);
                shm.client_pid.store(0, Relaxed);
                shm.delay_frames.store(0, Relaxed);
                shm.late_blocks.store(0, Relaxed);
                shm.to_daw.reset();
                shm.from_daw.reset();
                shm.lease.fetch_add(1, Release);
                shm.state.store(slot_state::FREE, Release);
                return None;
            }
            _ => {
                self.reset();
                return None;
            }
        }
        let daw_block = shm.daw_block.load(Acquire) as usize;
        if daw_block == 0 || daw_block > 4096 {
            self.reset();
            return None;
        }
        let e_max = max_engine_block.max(1);
        if daw_block != self.last_daw_block || e_max != self.last_engine_max {
            self.last_daw_block = daw_block;
            self.last_engine_max = e_max;
            self.target = target_delay(e_max, daw_block, 0.90);
            shm.delay_frames.store(0, Relaxed);
            self.armed = false;
        }
        Some(daw_block)
    }

    /// Reads `out.len()` frames from the DAW into `out` (zeroing on startup/underrun).
    pub fn read_from_daw(&mut self, shm: &ClientShm, out: &mut [Frame], max_engine_block: usize) -> bool {
        let e_max = max_engine_block.max(out.len());
        let Some(daw_block) = self.prepare(shm, e_max) else {
            out.fill([0.0; CHANNELS]);
            return false;
        };
        let avail = shm.from_daw.available();
        if !self.armed {
            if avail >= self.target {
                self.armed = true;
                if avail > self.target + daw_block + e_max {
                    shm.from_daw.skip(avail - self.target);
                }
                // Both rings start at the same frame. At priming, measure the
                // total A1-to-DAW-to-strip offset, including callback quantization.
                let returned = shm.from_daw.read_pos.load(Relaxed);
                shm.delay_frames
                    .store(self.sent.saturating_sub(returned).min(CAP as u64) as u32, Release);
                shm.from_daw.read(out);
            } else {
                out.fill([0.0; CHANNELS]);
            }
        } else if avail < out.len() {
            shm.late_blocks.fetch_add(1, Relaxed);
            out.fill([0.0; CHANNELS]);
            self.armed = false;
        } else {
            if avail > self.target + 2 * daw_block + e_max {
                shm.from_daw.skip(avail - self.target);
            }
            shm.from_daw.read(out);
        }
        true
    }

    /// Writes `bus_out` to the DAW and returns `true` when at least one `daw_block` is ready.
    pub fn write_to_daw(&mut self, shm: &ClientShm, bus_out: &[Frame]) -> bool {
        if shm.state.load(Acquire) != slot_state::ACTIVE {
            return false;
        }
        let daw_block = self.last_daw_block;
        if daw_block == 0 {
            return false;
        }
        if shm.to_daw.write(bus_out) != bus_out.len() {
            shm.late_blocks.fetch_add(1, Relaxed);
        }
        self.sent = self.sent.saturating_add(bus_out.len() as u64);
        shm.engine_seq.fetch_add(1, Release);
        shm.to_daw.available() >= daw_block
    }

    /// Combined read + write step for simulations.
    pub fn exchange(&mut self, shm: &ClientShm, bus_out: &[Frame], out: &mut [Frame], max_engine_block: usize) -> bool {
        let e_max = max_engine_block.max(bus_out.len());
        if !self.read_from_daw(shm, out, e_max) {
            return false;
        }
        self.write_to_daw(shm, bus_out)
    }
}

/// DAW-side callback helper: reads one `daw_block` from `to_daw` (if ready) and writes `out`
/// back to `from_daw`. Returns `false` if `to_daw` didn't have enough frames yet (underrun).
pub fn daw_step(shm: &ClientShm, in_buf: &mut [Frame], out_buf: &[Frame]) -> bool {
    let ok = shm.to_daw.available() >= in_buf.len();
    if ok {
        shm.to_daw.read(in_buf);
    } else {
        shm.late_blocks.fetch_add(1, Relaxed);
        in_buf.fill([0.0; CHANNELS]);
    }
    shm.from_daw.write(out_buf);
    shm.client_seq.fetch_add(1, Release);
    ok
}

#[cfg(windows)]
pub mod ipc;
pub const CLASS_PREFIX: u32 = 0x87ec1200;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_samples_and_corrupted_indices_stay_safe() {
        let shm = Box::new(ClientShm::default());
        shm.state.store(slot_state::ACTIVE, Release);
        shm.daw_block.store(64, Release);
        // Write NaN / Inf into `from_daw`, then corrupt write_pos far ahead.
        let bad = [[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5, 0.0, 0.0, 0.0, 0.0]; 64];
        shm.from_daw.write(&bad);
        let mut out = [[9.0; 8]; 64];
        let ring = ShmRing::default();
        ring.write(&bad);
        ring.read(&mut out);
        assert_eq!(out[0], [0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0]);

        ring.write_pos.store(u64::MAX - 5, Release);
        ring.read_pos.store(10, Release);
        assert!(ring.available() <= CAP);
        ring.read(&mut out);

        // Reclaim transitions to FREE and resets rings.
        shm.state.store(slot_state::RECLAIM, Release);
        let mut link = EngineLink::new();
        assert!(!link.read_from_daw(&shm, &mut out, 64));
        assert_eq!(shm.state.load(Acquire), slot_state::FREE);
    }
}
