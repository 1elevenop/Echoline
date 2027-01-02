//! Connects audio devices to the mixer: WASAPI devices, sample formats, and the link between two
//! device clocks. ASIO follows (docs/ROADMAP-MIXER.md, M12).

pub mod asio;
pub mod format;
pub mod link;
pub mod position;
pub mod sinc;
pub mod time;
#[cfg(windows)]
pub mod wasapi;
