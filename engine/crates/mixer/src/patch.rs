//! ASIO channel patch routing (`Patch.asio[]` and `Patch.OutA1[]`..`OutA5[]`) with 5 ms fade
//! out and in on every change.

use echoline_dsp::CHANNELS;
use echoline_dsp::gain::Ramp;

pub const MAX_ASIO_CHANNELS: usize = 64;
pub const ASIO_INPUTS: usize = crate::HARDWARE_STRIPS * 2;
pub const ASIO_BUSES: usize = 5;

/// One patched ASIO channel connection that fades out the old channel before fading in the new
/// one.
#[derive(Clone, Copy, Debug)]
pub struct FadeRoute {
    current: usize,
    pending: usize,
    fading_out: bool,
    ramp: Ramp,
}

impl FadeRoute {
    pub fn new(initial: usize, rate: f32) -> Self {
        Self {
            current: initial,
            pending: initial,
            fading_out: false,
            ramp: Ramp::new(if initial == 0 { 0.0 } else { 1.0 }, rate),
        }
    }

    pub fn set(&mut self, channel: usize) {
        if !self.fading_out {
            if channel == self.current {
                self.ramp.set(if channel == 0 { 0.0 } else { 1.0 });
                return;
            }
            if self.current == 0 {
                self.current = channel;
                self.pending = channel;
                self.ramp.set(1.0);
            } else {
                self.pending = channel;
                self.fading_out = true;
                self.ramp.set(0.0);
            }
        } else {
            self.pending = channel;
        }
    }

    pub fn target(&self) -> usize {
        if self.fading_out { self.pending } else { self.current }
    }

    /// Drives `gains.len()` samples, calling `f(channel_1based, offset, gain_slice)` for up to two
    /// segments (fading out the previous channel, then fading in the new one). `None` means a
    /// steady gain of `1.0`.
    pub fn drive(&mut self, gains: &mut [f32], mut f: impl FnMut(usize, usize, Option<&[f32]>)) {
        let n = gains.len();
        if !self.fading_out && self.ramp.settled() {
            if self.current != 0 {
                f(self.current, 0, None);
            }
            return;
        }
        if !self.fading_out {
            for g in gains.iter_mut() {
                *g = self.ramp.advance();
            }
            if self.current != 0 {
                f(self.current, 0, Some(gains));
            }
            return;
        }
        let mut split = n;
        for (i, g) in gains.iter_mut().enumerate() {
            *g = self.ramp.advance();
            if self.ramp.settled() {
                split = i + 1;
                break;
            }
        }
        if self.current != 0 {
            f(self.current, 0, Some(&gains[..split]));
        }
        if self.ramp.settled() {
            self.current = self.pending;
            self.fading_out = false;
            if self.current != 0 {
                self.ramp.set(1.0);
                if split < n {
                    for g in gains[split..].iter_mut() {
                        *g = self.ramp.advance();
                    }
                    f(self.current, split, Some(&gains[split..]));
                }
            }
        }
    }
}

/// Fade state for all 10 hardware-strip ASIO inputs and 5x8 bus ASIO outputs.
#[derive(Clone, Debug)]
pub struct AsioPatch {
    pub fx_inputs: [FadeRoute; 4],
    pub fx_outputs: [FadeRoute; 4],
    /// The first four channels carry FX1 L/R and FX2 L/R.
    pub incoming: Vec<echoline_dsp::Frame>,
    pub outgoing: Vec<echoline_dsp::Frame>,
    pub external_frames: usize,
    pub inputs: [FadeRoute; ASIO_INPUTS],
    pub outputs: [[FadeRoute; CHANNELS]; ASIO_BUSES],
}

impl AsioPatch {
    pub fn new(rate: f32) -> Self {
        Self {
            inputs: std::array::from_fn(|i| FadeRoute::new(i + 1, rate)),
            fx_inputs: std::array::from_fn(|_| FadeRoute::new(0, rate)),
            fx_outputs: std::array::from_fn(|_| FadeRoute::new(0, rate)),
            incoming: vec![[0.0; CHANNELS]; 512],
            outgoing: vec![[0.0; CHANNELS]; 512],
            external_frames: 0,
            outputs: std::array::from_fn(|b| {
                std::array::from_fn(|c| FadeRoute::new(if b == 0 { c + 1 } else { 0 }, rate))
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_fades_to_zero_before_changing_channel() {
        let mut r = FadeRoute::new(1, 48000.0);
        let mut gains = [0.0; 512];
        let mut seen = vec![];
        r.set(4);
        r.drive(&mut gains, |ch, off, g| {
            let g = g.unwrap();
            seen.push((ch, off, g.len(), g[0], *g.last().unwrap()));
        });
        assert_eq!(seen.len(), 2);
        // First segment fades channel 1 down to exact 0.0 in 240 frames.
        assert_eq!(seen[0].0, 1);
        assert_eq!((seen[0].1, seen[0].2), (0, 240));
        assert!(seen[0].3 > 0.99 && seen[0].4 == 0.0);
        // Second segment fades channel 4 up from near 0.0 to 1.0 over the rest of the block.
        assert_eq!(seen[1].0, 4);
        assert_eq!((seen[1].1, seen[1].2), (240, 272));
        assert!(seen[1].3 > 0.0 && seen[1].3 < 0.01 && seen[1].4 == 1.0);

        // Next block is steady 1.0 on channel 4.
        let mut steady = false;
        r.drive(&mut gains, |ch, off, g| {
            assert_eq!((ch, off), (4, 0));
            assert!(g.is_none());
            steady = true;
        });
        assert!(steady);
    }

    #[test]
    fn switching_from_zero_fades_in_smoothly() {
        let mut r = FadeRoute::new(0, 48000.0);
        let mut gains = [0.0; 128];
        r.drive(&mut gains, |_, _, _| panic!("off route must not emit"));
        r.set(7);
        let mut called = false;
        r.drive(&mut gains, |ch, off, g| {
            let g = g.unwrap();
            assert_eq!((ch, off, g.len()), (7, 0, 128));
            assert!(g[0] > 0.0 && g[0] < 0.01);
            assert!(g[127] > 0.5 && g[127] < 0.6);
            called = true;
        });
        assert!(called);
    }
}
