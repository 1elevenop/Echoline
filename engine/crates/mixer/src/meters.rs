//! Levels for the app, written by the audio thread. Reading a peak resets it, like the cable
//! meters in the driver, so one reader should poll them.

use crate::{BUSES, HARDWARE_STRIPS, STRIPS};
use echoline_dsp::{CHANNELS, Frame};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

type Peaks<const N: usize> = [[AtomicU32; CHANNELS]; N];

#[derive(Default)]
pub struct Meters {
    /// Before anything: what comes into the strip.
    strip_in: Peaks<STRIPS>,
    /// After the strip's effects, fader and mute.
    strip_out: Peaks<STRIPS>,
    bus: Peaks<BUSES>,
    comp: [AtomicU32; HARDWARE_STRIPS],
    gate: [AtomicU32; HARDWARE_STRIPS],
    frames: AtomicU64,
}

/// Not-negative floats sort like their bit patterns, so an integer maximum is the float maximum.
fn raise(to: &[AtomicU32; CHANNELS], peaks: &Frame) {
    for c in 0..CHANNELS {
        to[c].fetch_max(peaks[c].to_bits(), Relaxed);
    }
}

fn take(from: &[AtomicU32; CHANNELS]) -> Frame {
    std::array::from_fn(|c| f32::from_bits(from[c].swap(0, Relaxed)))
}

pub(crate) fn peaks(block: &[Frame]) -> Frame {
    let mut p = [0.0f32; CHANNELS];
    for f in block {
        for c in 0..CHANNELS {
            p[c] = p[c].max(f[c].abs());
        }
    }
    p
}

impl Meters {
    pub fn take_strip_in(&self, i: usize) -> Frame {
        take(&self.strip_in[i])
    }
    pub fn take_strip_out(&self, i: usize) -> Frame {
        take(&self.strip_out[i])
    }
    pub fn take_bus(&self, i: usize) -> Frame {
        take(&self.bus[i])
    }
    /// How much the compressor turns down now, in dB.
    pub fn comp_reduction_db(&self, i: usize) -> f32 {
        f32::from_bits(self.comp[i].load(Relaxed))
    }
    /// The gate's gain now: 1 = open.
    pub fn gate_gain(&self, i: usize) -> f32 {
        f32::from_bits(self.gate[i].load(Relaxed))
    }
    /// Frames mixed since the start. It stands still when the audio stops.
    pub fn frames(&self) -> u64 {
        self.frames.load(Relaxed)
    }

    pub(crate) fn put_strip_in(&self, i: usize, p: &Frame) {
        raise(&self.strip_in[i], p);
    }
    pub(crate) fn put_strip_out(&self, i: usize, p: &Frame) {
        raise(&self.strip_out[i], p);
    }
    pub(crate) fn put_bus(&self, i: usize, p: &Frame) {
        raise(&self.bus[i], p);
    }
    pub(crate) fn put_dynamics(&self, i: usize, comp_db: f32, gate: f32) {
        self.comp[i].store(comp_db.to_bits(), Relaxed);
        self.gate[i].store(gate.to_bits(), Relaxed);
    }
    pub(crate) fn add_frames(&self, n: usize) {
        self.frames.fetch_add(n as u64, Relaxed);
    }
}
