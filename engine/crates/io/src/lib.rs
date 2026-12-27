//! Connects audio devices to the mixer. Now: the link between two clocks. WASAPI and ASIO follow
//! (docs/ROADMAP-MIXER.md, M11 step 3 and M12).

pub mod link;
pub mod sinc;
