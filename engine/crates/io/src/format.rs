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
    Float64,
    /// This many bits (16 to 24) in the lower part of 4 bytes.
    Int32Low(u8),
}

impl Sample {
    pub fn bytes(self) -> usize {
        match self {
            Self::Int16 => 2,
            Self::Int24 => 3,
            Self::Float32 | Self::Int32 | Self::Int32Low(_) => 4,
            Self::Float64 => 8,
        }
    }

    fn get(self, s: &[u8]) -> f32 {
        let int32 = || i32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        match self {
            Self::Float32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            Self::Int16 => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
            Self::Int24 => (i32::from_le_bytes([0, s[0], s[1], s[2]]) as f64 / 2f64.powi(31)) as f32,
            Self::Int32 => (int32() as f64 / 2f64.powi(31)) as f32,
            Self::Float64 => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as f32,
            // The shift drops the upper bits, which some drivers do not fill with the sign.
            Self::Int32Low(bits) => ((int32() << (32 - bits)) as f64 / 2f64.powi(31)) as f32,
        }
    }

    /// Integers stop at their limits, and NaN becomes 0.
    fn put(self, x: f32, s: &mut [u8]) {
        let int = |bits: u8| {
            let top = f64::from(1u32 << (bits - 1));
            (f64::from(x) * top).round().clamp(-top, top - 1.0) as i32
        };
        match self {
            Self::Float32 => s.copy_from_slice(&x.to_le_bytes()),
            Self::Int16 => s.copy_from_slice(&(int(16) as i16).to_le_bytes()),
            Self::Int24 => s.copy_from_slice(&int(24).to_le_bytes()[..3]),
            // Whole 24-bit steps: many devices take only the upper 24 bits.
            Self::Int32 => s.copy_from_slice(&(int(24) << 8).to_le_bytes()),
            Self::Float64 => s.copy_from_slice(&f64::from(x).to_le_bytes()),
            Self::Int32Low(bits) => s.copy_from_slice(&int(bits).to_le_bytes()),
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
            *x = f.sample.get(s);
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
            f.sample.put(x, s);
        }
    }
}

/// Reads one channel of a device that keeps its channels apart (ASIO) into channel `c` of the
/// frames. A value that is not a number becomes 0: a filter would keep it forever.
pub fn read_channel(sample: Sample, bytes: &[u8], out: &mut [Frame], c: usize) {
    for (frame, s) in out.iter_mut().zip(bytes.chunks_exact(sample.bytes())) {
        let x = sample.get(s);
        frame[c] = if x.is_finite() { x } else { 0.0 };
    }
}

/// Writes one channel of a device that keeps its channels apart.
pub fn write_channel(sample: Sample, x: &[f32], bytes: &mut [u8]) {
    for (&x, s) in x.iter().zip(bytes.chunks_exact_mut(sample.bytes())) {
        sample.put(if x.is_finite() { x } else { 0.0 }, s);
    }
}

/// One planar input channel passed directly to the graph without a link.
pub struct ChannelIn<'a> {
    pub sample: Sample,
    pub bytes: &'a [u8],
}

/// One planar output channel written directly by the graph without a link.
pub struct ChannelOut<'a> {
    pub sample: Sample,
    pub bytes: &'a mut [u8],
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

    const ALL: [(Sample, f32); 9] = [
        (Sample::Float32, 0.0),
        (Sample::Float64, 0.0),
        (Sample::Int16, 1.6e-5),
        (Sample::Int24, 1e-7),
        (Sample::Int32, 1e-7),
        (Sample::Int32Low(16), 1.6e-5),
        (Sample::Int32Low(18), 4e-6),
        (Sample::Int32Low(20), 1e-6),
        (Sample::Int32Low(24), 1e-7),
    ];

    #[test]
    fn single_channels_survive_a_round_trip_and_leave_the_others_alone() {
        let x = noise(8, 0.99, 800);
        for (sample, error) in ALL {
            let mut b = vec![0xAA; sample.bytes() * x.len()];
            write_channel(sample, &x, &mut b);
            let mut y = vec![[9.0; 8]; x.len()];
            read_channel(sample, &b, &mut y, 5);
            for (a, b) in x.iter().zip(&y) {
                assert!((b[5] - a).abs() <= error, "{sample:?}: {} {a}", b[5]);
                assert_eq!((b[4], b[6]), (9.0, 9.0));
            }
        }
    }

    #[test]
    fn single_channels_stop_at_the_limits() {
        for (sample, error) in ALL {
            let mut b = vec![0xAA; sample.bytes() * 5];
            write_channel(sample, &[4.0, -4.0, f32::NAN, f32::INFINITY, -1.0], &mut b);
            let mut y = [[9.0; 8]; 5];
            read_channel(sample, &b, &mut y, 0);
            let y = y.map(|f| f[0]);
            if matches!(sample, Sample::Float32 | Sample::Float64) {
                assert_eq!(y, [4.0, -4.0, 0.0, 0.0, -1.0], "{sample:?}");
            } else {
                assert!(y[0] <= 1.0 && y[0] >= 1.0 - 2.0 * error, "{sample:?}: {}", y[0]);
                assert_eq!(y[1..], [-1.0, 0.0, 0.0, -1.0], "{sample:?}");
            }
        }
        let mut y = [[9.0; 8]];
        read_channel(Sample::Float32, &f32::NAN.to_le_bytes(), &mut y, 0);
        assert_eq!(y[0][0], 0.0);
        // -1 in 24 bits, with zeros in place of the sign above it.
        read_channel(Sample::Int32Low(24), &0x0080_0000i32.to_le_bytes(), &mut y, 0);
        assert_eq!(y[0][0], -1.0);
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
