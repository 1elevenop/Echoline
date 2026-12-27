//! Between a device's bytes and the mixer's frames.

use echoline_dsp::{CHANNELS, Frame};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    Float32,
    Int16,
    /// 3 bytes.
    Int24,
    /// 24 bits (or 32) in the upper part of 4 bytes.
    Int32,
}

impl Sample {
    pub fn bytes(self) -> usize {
        match self {
            Self::Int16 => 2,
            Self::Int24 => 3,
            Self::Float32 | Self::Int32 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub sample: Sample,
    pub channels: usize,
    pub rate: u32,
}

impl Format {
    pub fn frame_bytes(&self) -> usize {
        self.sample.bytes() * self.channels
    }
}

/// Reads device bytes into frames. A mono device goes to left and right; channels above 8 are ignored.
pub fn decode(f: &Format, bytes: &[u8], out: &mut [Frame]) {
    let size = f.sample.bytes();
    for (frame, b) in out.iter_mut().zip(bytes.chunks_exact(f.frame_bytes())) {
        *frame = [0.0; CHANNELS];
        for (x, s) in frame.iter_mut().zip(b.chunks_exact(size)) {
            *x = match f.sample {
                Sample::Float32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                Sample::Int16 => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
                Sample::Int24 => (i32::from_le_bytes([0, s[0], s[1], s[2]]) as f64 / 2f64.powi(31)) as f32,
                Sample::Int32 => (i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2f64.powi(31)) as f32,
            };
        }
        if f.channels == 1 {
            frame[1] = frame[0];
        }
    }
}

/// Writes frames as device bytes. A mono device gets the average of left and right.
pub fn encode(f: &Format, frames: &[Frame], bytes: &mut [u8]) {
    let size = f.sample.bytes();
    for (frame, b) in frames.iter().zip(bytes.chunks_exact_mut(f.frame_bytes())) {
        for (c, s) in b.chunks_exact_mut(size).enumerate() {
            let x = match (f.channels, c) {
                (1, _) => (frame[0] + frame[1]) * 0.5,
                (_, 0..CHANNELS) => frame[c],
                _ => 0.0,
            };
            // "as" stops at the limits of the integer; NaN becomes 0.
            match f.sample {
                Sample::Float32 => s.copy_from_slice(&x.to_le_bytes()),
                Sample::Int16 => s.copy_from_slice(&((x * 32768.0).round() as i16).to_le_bytes()),
                Sample::Int24 => {
                    let v = ((f64::from(x) * 8_388_608.0).round() as i32).clamp(-8_388_608, 8_388_607);
                    s.copy_from_slice(&v.to_le_bytes()[..3]);
                }
                Sample::Int32 => {
                    // Whole 24-bit steps: many devices take only the upper 24 bits.
                    let v = ((f64::from(x) * 8_388_608.0).round() as i32).clamp(-8_388_608, 8_388_607);
                    s.copy_from_slice(&(v << 8).to_le_bytes());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_testkit::noise;

    #[test]
    fn every_format_survives_a_round_trip() {
        let x: Vec<Frame> = noise(8, 0.99, 800).chunks(8).map(|c| c.try_into().unwrap()).collect();
        for (sample, error) in [
            (Sample::Float32, 0.0),
            (Sample::Int16, 1.6e-5),
            (Sample::Int24, 1e-7),
            (Sample::Int32, 1e-7),
        ] {
            for channels in [2, 6, 8, 10] {
                let f = Format {
                    sample,
                    channels,
                    rate: 48000,
                };
                let mut b = vec![0xAA; f.frame_bytes() * x.len()];
                encode(&f, &x, &mut b);
                let mut y = vec![[9.0; 8]; x.len()];
                decode(&f, &b, &mut y);
                for (a, b) in x.iter().zip(&y) {
                    for c in 0..8 {
                        let want = if c < channels { a[c] } else { 0.0 };
                        assert!((b[c] - want).abs() <= error, "{f:?}: {} {want}", b[c]);
                    }
                }
            }
        }
    }

    #[test]
    fn mono_and_overload() {
        let f = Format {
            sample: Sample::Int16,
            channels: 1,
            rate: 48000,
        };
        let mut b = [0; 4];
        encode(
            &f,
            &[[0.5, 0.25, 1., 1., 1., 1., 1., 1.], [4.0, 4.0, 0., 0., 0., 0., 0., 0.]],
            &mut b,
        );
        let mut y = [[0.0; 8]; 2];
        decode(&f, &b, &mut y);
        assert_eq!(y[0], [0.375, 0.375, 0., 0., 0., 0., 0., 0.]);
        assert!(y[1][0] > 0.999);
        encode(
            &Format {
                sample: Sample::Int32,
                channels: 1,
                rate: 1,
            },
            &[[f32::NAN; 8]],
            &mut b,
        );
        assert_eq!(b, [0; 4]);
    }
}
