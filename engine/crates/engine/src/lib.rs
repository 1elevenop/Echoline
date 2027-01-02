//! The Echoline audio engine: connects devices to the mixer and takes commands.
//!
//! Threads:
//! - the clock thread runs the mix: on output A1's device, or on an internal clock without one;
//! - one thread per other device moves audio through an `echoline_io::link`;
//! - the housekeeping thread saves settings and publishes levels;
//! - the recorder's disk thread writes files while a recording runs;
//! - pipe threads answer commands (Windows).

pub mod asio;
pub mod config;
pub mod core;
#[cfg(windows)]
mod devices;
pub mod graph;
pub mod levels;
pub mod mp3;
#[cfg(windows)]
pub mod pipe;
pub mod player;
pub mod player_mf;
pub mod recorder;
pub mod requests;
#[cfg(windows)]
mod security;
pub mod take;
pub mod tap;
pub mod vban;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
mod virtual_io;
