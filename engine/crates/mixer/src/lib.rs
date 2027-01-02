//! The Echoline mixer: 8 strips into 8 buses, 8 channels each, 32-bit float.
//!
//! [`create`] returns two halves. The [`Controller`] stays with the app: it checks, stores, saves
//! and loads settings. The [`Mixer`] goes to the audio thread. They talk only through a lock-free
//! queue (settings) and atomic numbers (levels), so the app can never block the audio.

#![forbid(unsafe_code)]

pub mod control;
pub mod meters;
pub mod mix;
pub mod params;
pub mod patch;
mod preset;
pub mod state;

pub use control::{Controller, create};
pub use meters::Meters;
pub use mix::{InsertIo, Mixer, Taps};
pub use params::P;
pub use patch::{ASIO_BUSES, ASIO_INPUTS, AsioPatch, MAX_ASIO_CHANNELS};
pub use state::State;

/// Strips 0-4 are hardware (stereo), 5-7 are virtual (8 channels).
pub const STRIPS: usize = 8;
pub const HARDWARE_STRIPS: usize = 5;
/// Number of channels of the insert ASIO device: 5 x 2 + 3 x 8.
pub const INSERT_CHANNELS: usize = 34;
/// Buses 0-4 are A1-A5, 5-7 are B1-B3.
pub const BUSES: usize = 8;
