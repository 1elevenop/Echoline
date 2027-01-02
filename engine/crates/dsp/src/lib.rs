//! Audio processing for the Echoline Mixer.
//!
//! Rules for everything in this crate: `process` calls never allocate, lock, log or panic on
//! audio data, and every setting change is spread over a few milliseconds so it does not click.
//! Constructors allocate; create processors before the audio starts.

#![forbid(unsafe_code)]

/// Channels in every block. Stereo sources use channels 0 and 1.
/// Surround order: FL, FR, FC, LFE, RL, RR, SL, SR.
pub const CHANNELS: usize = 8;

/// One moment of audio, all channels.
pub type Frame = [f32; CHANNELS];

/// Length of a setting change, in seconds.
pub const RAMP_SECONDS: f32 = 0.005;

pub mod denoise;
pub mod dynamics;
pub mod eq;
pub mod gain;
pub mod matrix;
pub mod multiband;
pub mod multitap;
pub mod pitch;
pub mod reverb;
pub mod spatial;
pub mod voice;
