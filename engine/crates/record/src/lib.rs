//! Writes audio files: WAV, BWF (WAV with production data) and AIFF.
//!
//! This code writes to a disk, so it must never run on the audio thread. The recorder gives it
//! audio from a queue (docs/ROADMAP-MIXER.md, M13).

#![forbid(unsafe_code)]

mod read;
pub use read::Reader;

use echoline_dsp::{CHANNELS, Frame};
use std::io::{self, Seek, SeekFrom, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Wav,
    Bwf,
    Aiff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Int16,
    Int24,
    Float32,
}

impl Depth {
    fn bytes(self) -> usize {
        match self {
            Self::Int16 => 2,
            Self::Int24 => 3,
            Self::Float32 => 4,
        }
    }
}

/// The production data in a BWF file. Texts that are too long are cut.
#[derive(Clone, Debug, Default)]
pub struct Production {
    pub description: String,
    pub originator: String,
    /// `yyyy-mm-dd`, local time.
    pub date: String,
    /// `hh:mm:ss`, local time.
    pub time: String,
    /// Start of the recording in frames since midnight.
    pub start_frame: u64,
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub container: Container,
    pub depth: Depth,
    /// 1 to 8; the first channels of every frame are written.
    pub channels: usize,
    pub rate: u32,
    pub production: Production,
}

/// AIFF and plain WAV sizes are 32-bit.
const MAX_32: u64 = u32::MAX as u64;

impl Spec {
    /// The longest file of this kind, in frames. WAV and BWF have no limit in practice.
    pub fn max_frames(&self) -> u64 {
        match self.container {
            Container::Wav | Container::Bwf => u64::MAX,
            Container::Aiff => {
                let header = aiff_header(self, 0).len() as u64;
                (MAX_32 - header - 8) / (self.channels * self.depth.bytes()) as u64
            }
        }
    }
}

/// Writes one file. Call [`Writer::finish`] at the end. After a crash the file is complete up to
/// the last [`Writer::save_header`].
pub struct Writer<W: Write + Seek> {
    out: W,
    spec: Spec,
    bytes: Vec<u8>,
    data_start: u64,
    data_len: u64,
    /// Data sizes above this need RF64. A field, so that tests need no 4 GB file.
    wav_limit: u64,
}

impl<W: Write + Seek> Writer<W> {
    pub fn new(mut out: W, spec: Spec) -> io::Result<Self> {
        if !(1..=CHANNELS).contains(&spec.channels) || spec.rate == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "wrong channel count or sample rate",
            ));
        }
        let header = match spec.container {
            Container::Aiff => aiff_header(&spec, 0),
            _ => wav_header(&spec, 0, false),
        };
        out.write_all(&header)?;
        let data_start = header.len() as u64;
        Ok(Self {
            out,
            spec,
            bytes: Vec::new(),
            data_start,
            data_len: 0,
            wav_limit: MAX_32 - data_start - 8,
        })
    }

    pub fn get_ref(&self) -> &W {
        &self.out
    }

    pub fn frames(&self) -> u64 {
        self.data_len / (self.spec.channels * self.spec.depth.bytes()) as u64
    }

    /// Adds audio. Integer formats cut values above full scale.
    pub fn write(&mut self, block: &[Frame]) -> io::Result<()> {
        let big = self.spec.container == Container::Aiff;
        self.bytes.clear();
        for f in block {
            for &x in &f[..self.spec.channels] {
                match self.spec.depth {
                    Depth::Int16 => {
                        let v = (x * 32768.0).round() as i16; // "as" stops at the limits; NaN becomes 0
                        self.bytes.extend(if big { v.to_be_bytes() } else { v.to_le_bytes() });
                    }
                    Depth::Int24 => {
                        let v = ((f64::from(x) * 8_388_608.0).round() as i32).clamp(-8_388_608, 8_388_607);
                        let b = v.to_le_bytes();
                        self.bytes
                            .extend(if big { [b[2], b[1], b[0]] } else { [b[0], b[1], b[2]] });
                    }
                    Depth::Float32 => self.bytes.extend(if big { x.to_be_bytes() } else { x.to_le_bytes() }),
                }
            }
        }
        let len = self.data_len + self.bytes.len() as u64;
        if big && len > MAX_32 - self.data_start - 8 {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "an AIFF file cannot be larger than 4 GB",
            ));
        }
        self.out.write_all(&self.bytes)?;
        self.data_len = len;
        Ok(())
    }

    /// Writes the current length into the header, so that the file is usable from here on even
    /// if the program or the PC stops.
    pub fn save_header(&mut self) -> io::Result<()> {
        let header = match self.spec.container {
            Container::Aiff => aiff_header(&self.spec, self.data_len),
            _ => wav_header(&self.spec, self.data_len, self.data_len > self.wav_limit),
        };
        debug_assert_eq!(header.len() as u64, self.data_start);
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&header)?;
        self.out.seek(SeekFrom::Start(self.data_start + self.data_len))?;
        self.out.flush()
    }

    pub fn finish(mut self) -> io::Result<W> {
        if self.data_len % 2 == 1 {
            self.out.write_all(&[0])?; // chunks have an even length
        }
        self.save_header()?;
        Ok(self.out)
    }
}

/// Standard speaker positions, as the cables use them: mono, stereo, quad, 5.1, 7.1.
fn speaker_mask(channels: usize) -> u32 {
    match channels {
        1 => 0x4,
        2 => 0x3,
        4 => 0x33,
        6 => 0x3F,
        8 => 0x63F,
        _ => 0, // no standard layout
    }
}

fn text(out: &mut Vec<u8>, s: &str, len: usize) {
    // The BWF standard allows only ASCII here.
    let mut b: Vec<u8> = s
        .chars()
        .map(|c| if c.is_ascii() && !c.is_control() { c as u8 } else { b'_' })
        .collect();
    b.resize(len, 0);
    out.extend(b);
}

fn wav_header(s: &Spec, data: u64, rf64: bool) -> Vec<u8> {
    let sample = s.depth.bytes();
    let frame = sample * s.channels;
    let float = s.depth == Depth::Float32;
    let padded = data + data % 2;
    let mut h = Vec::with_capacity(800);
    h.extend(if rf64 { b"RF64" } else { b"RIFF" });
    h.extend([0; 4]); // the size, filled in below
    h.extend(b"WAVE");
    // Room for the 64-bit sizes; a file that stays small keeps it as an ignored JUNK chunk.
    h.extend(if rf64 { b"ds64" } else { b"JUNK" });
    h.extend(28u32.to_le_bytes());
    let ds64 = h.len();
    h.extend([0; 28]);
    if s.container == Container::Bwf {
        let p = &s.production;
        h.extend(b"bext");
        h.extend(602u32.to_le_bytes());
        text(&mut h, &p.description, 256);
        text(&mut h, &p.originator, 32);
        text(&mut h, "", 32);
        text(&mut h, &p.date, 10);
        text(&mut h, &p.time, 8);
        h.extend(p.start_frame.to_le_bytes());
        h.extend(1u16.to_le_bytes()); // version
        h.extend([0; 64 + 190]);
    }
    // More than stereo or more than 16 bits needs the extensible form.
    let extensible = s.channels > 2 || s.depth == Depth::Int24;
    let tag: u16 = if float { 3 } else { 1 };
    h.extend(b"fmt ");
    h.extend(if extensible { 40u32 } else { 16 }.to_le_bytes());
    h.extend(if extensible { 0xFFFE } else { tag }.to_le_bytes());
    h.extend((s.channels as u16).to_le_bytes());
    h.extend(s.rate.to_le_bytes());
    h.extend((s.rate * frame as u32).to_le_bytes());
    h.extend((frame as u16).to_le_bytes());
    h.extend((sample as u16 * 8).to_le_bytes());
    if extensible {
        h.extend(22u16.to_le_bytes());
        h.extend((sample as u16 * 8).to_le_bytes());
        h.extend(speaker_mask(s.channels).to_le_bytes());
        h.extend(tag.to_le_bytes());
        h.extend([
            0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
        ]);
    }
    let frames = data / frame as u64;
    if float {
        h.extend(b"fact");
        h.extend(4u32.to_le_bytes());
        h.extend((frames.min(MAX_32) as u32).to_le_bytes());
    }
    h.extend(b"data");
    h.extend(if rf64 { u32::MAX } else { data as u32 }.to_le_bytes());

    let riff = h.len() as u64 - 8 + padded;
    let small = if rf64 { u32::MAX } else { riff as u32 };
    h[4..8].copy_from_slice(&small.to_le_bytes());
    if rf64 {
        h[ds64..ds64 + 8].copy_from_slice(&riff.to_le_bytes());
        h[ds64 + 8..ds64 + 16].copy_from_slice(&data.to_le_bytes());
        h[ds64 + 16..ds64 + 24].copy_from_slice(&frames.to_le_bytes());
    }
    h
}

/// The sample rate as an 80-bit number, which AIFF uses.
fn extended(rate: u32) -> [u8; 10] {
    let shift = rate.leading_zeros();
    let mut b = [0; 10];
    b[..2].copy_from_slice(&((16383 + 31 - shift) as u16).to_be_bytes());
    b[2..6].copy_from_slice(&(rate << shift).to_be_bytes());
    b
}

fn aiff_header(s: &Spec, data: u64) -> Vec<u8> {
    // Plain AIFF has no floating point; AIFF-C does.
    let float = s.depth == Depth::Float32;
    let frames = data / (s.depth.bytes() * s.channels) as u64;
    let mut h = Vec::with_capacity(100);
    h.extend(b"FORM");
    h.extend([0; 4]);
    h.extend(if float { b"AIFC" } else { b"AIFF" });
    if float {
        h.extend(b"FVER");
        h.extend(4u32.to_be_bytes());
        h.extend(0xA280_5140u32.to_be_bytes());
    }
    h.extend(b"COMM");
    h.extend(if float { 24u32 } else { 18 }.to_be_bytes());
    h.extend((s.channels as u16).to_be_bytes());
    h.extend((frames as u32).to_be_bytes());
    h.extend((s.depth.bytes() as u16 * 8).to_be_bytes());
    h.extend(extended(s.rate));
    if float {
        h.extend(b"fl32");
        h.extend([0, 0]); // an empty name
    }
    h.extend(b"SSND");
    h.extend((data as u32 + 8).to_be_bytes());
    h.extend([0; 8]);
    let size = (h.len() as u64 - 8 + data + data % 2) as u32;
    h[4..8].copy_from_slice(&size.to_be_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_testkit::noise;
    use std::collections::HashMap;
    use std::io::Cursor;

    fn spec(container: Container, depth: Depth, channels: usize) -> Spec {
        Spec {
            container,
            depth,
            channels,
            rate: 48000,
            production: Production::default(),
        }
    }

    fn audio(frames: usize) -> Vec<Frame> {
        noise(4, 0.9, frames * 8)
            .chunks(8)
            .map(|c| c.try_into().unwrap())
            .collect()
    }

    fn u32_at(b: &[u8], at: usize, big: bool) -> u32 {
        let x = b[at..at + 4].try_into().unwrap();
        if big {
            u32::from_be_bytes(x)
        } else {
            u32::from_le_bytes(x)
        }
    }

    /// A small independent reader: chunk name → (offset, length).
    fn chunks(b: &[u8]) -> HashMap<String, (usize, usize)> {
        let big = &b[..4] == b"FORM";
        let mut m = HashMap::new();
        let mut at = 12;
        while at + 8 <= b.len() {
            let name = String::from_utf8(b[at..at + 4].to_vec()).unwrap();
            let mut len = u32_at(b, at + 4, big) as usize;
            if len == u32::MAX as usize {
                let (ds, _) = m["ds64"];
                len = u64::from_le_bytes(b[ds + 8..ds + 16].try_into().unwrap()) as usize;
            }
            m.insert(name, (at + 8, len));
            at += 8 + len + len % 2;
        }
        assert_eq!(at, b.len(), "the chunks do not fill the file exactly");
        m
    }

    fn samples(b: &[u8], depth: Depth) -> Vec<f64> {
        let big = &b[..4] == b"FORM";
        let c = chunks(b);
        let (at, len) = if big {
            let (a, l) = c["SSND"];
            (a + 8, l - 8)
        } else {
            c["data"]
        };
        b[at..at + len]
            .chunks(depth.bytes())
            .map(|s| {
                let mut s = s.to_vec();
                if big {
                    s.reverse();
                }
                match depth {
                    Depth::Int16 => f64::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
                    Depth::Int24 => f64::from(i32::from_le_bytes([0, s[0], s[1], s[2]])) / 2f64.powi(31),
                    Depth::Float32 => f64::from(f32::from_le_bytes([s[0], s[1], s[2], s[3]])),
                }
            })
            .collect()
    }

    #[test]
    fn every_format_reads_back() {
        let x = audio(1001);
        for container in [Container::Wav, Container::Bwf, Container::Aiff] {
            for (depth, error) in [
                (Depth::Int16, 0.5 / 32768.0),
                (Depth::Int24, 0.51 / 8_388_608.0),
                (Depth::Float32, 0.0),
            ] {
                for channels in 1..=8 {
                    let mut w = Writer::new(Cursor::new(vec![]), spec(container, depth, channels)).unwrap();
                    for part in x.chunks(100) {
                        w.write(part).unwrap();
                    }
                    assert_eq!(w.frames(), 1001);
                    let b = w.finish().unwrap().into_inner();
                    assert_eq!(b.len() % 2, 0);
                    let big = container == Container::Aiff;
                    assert_eq!(u32_at(&b, 4, big) as usize, b.len() - 8);
                    let got = samples(&b, depth);
                    let want: Vec<f32> = x.iter().flat_map(|f| f[..channels].to_vec()).collect();
                    assert_eq!(got.len(), want.len());
                    for (g, w) in got.iter().zip(&want) {
                        assert!(
                            (g - f64::from(*w)).abs() <= error,
                            "{container:?} {depth:?} {channels}: {g} {w}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn full_scale_is_cut_and_never_wraps() {
        for depth in [Depth::Int16, Depth::Int24] {
            let mut w = Writer::new(Cursor::new(vec![]), spec(Container::Wav, depth, 3)).unwrap();
            w.write(&[[1.5, -1.5, f32::NAN, 0.0, 0.0, 0.0, 0.0, 0.0]]).unwrap();
            let got = samples(&w.finish().unwrap().into_inner(), depth);
            assert!(got[0] > 0.9999 && got[1] == -1.0 && got[2] == 0.0, "{got:?}");
        }
    }

    #[test]
    fn long_files_become_rf64() {
        let x = audio(500);
        let mut w = Writer::new(Cursor::new(vec![]), spec(Container::Bwf, Depth::Int24, 2)).unwrap();
        w.wav_limit = 1000;
        w.write(&x).unwrap();
        let b = w.finish().unwrap().into_inner();
        assert_eq!(&b[..4], b"RF64");
        assert_eq!(u32_at(&b, 4, false), u32::MAX);
        let (ds, len) = chunks(&b)["ds64"];
        assert_eq!(len, 28);
        let long = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        assert_eq!((long(ds), long(ds + 8), long(ds + 16)), (b.len() as u64 - 8, 3000, 500));
        assert_eq!(samples(&b, Depth::Int24).len(), 1000);
    }

    #[test]
    fn a_saved_header_survives_a_crash() {
        let x = audio(300);
        let mut w = Writer::new(Cursor::new(vec![]), spec(Container::Wav, Depth::Int16, 2)).unwrap();
        w.write(&x[..200]).unwrap();
        w.save_header().unwrap();
        w.write(&x[200..]).unwrap();
        // No finish(): the first 200 frames are readable, and the rest follows them in place.
        let b = &w.out.get_ref()[..];
        let at = w.data_start as usize;
        assert_eq!(u32_at(b, at - 4, false), 800);
        assert_eq!(b.len(), at + 1200);
        assert_eq!(
            b[at + 800..at + 802],
            ((x[200][0] * 32768.0).round() as i16).to_le_bytes()
        );
    }

    #[test]
    fn production_data_is_in_place() {
        let mut s = spec(Container::Bwf, Depth::Int16, 1);
        s.production = Production {
            description: "Take 1 é".into(),
            originator: "Echoline".into(),
            date: "2026-12-27".into(),
            time: "11:23:24".into(),
            start_frame: 1_968_192_000,
        };
        let b = Writer::new(Cursor::new(vec![]), s)
            .unwrap()
            .finish()
            .unwrap()
            .into_inner();
        let (at, len) = chunks(&b)["bext"];
        assert_eq!(len, 602);
        assert_eq!(&b[at..at + 9], b"Take 1 _\0");
        assert_eq!(&b[at + 256..at + 264], b"Echoline");
        assert_eq!(&b[at + 320..at + 338], b"2026-12-2711:23:24");
        assert_eq!(b[at + 338..at + 346], 1_968_192_000u64.to_le_bytes());
    }

    #[test]
    fn the_longest_aiff_is_just_accepted() {
        let s = spec(Container::Aiff, Depth::Int24, 2);
        let mut w = Writer::new(Cursor::new(vec![]), s.clone()).unwrap();
        w.data_len = (s.max_frames() - 1) * 6;
        w.write(&audio(1)).unwrap();
        assert!(w.write(&audio(1)).is_err());
        assert_eq!(spec(Container::Bwf, Depth::Int24, 2).max_frames(), u64::MAX);
    }

    #[test]
    fn wrong_settings_are_refused() {
        for channels in [0, 9] {
            assert!(Writer::new(Cursor::new(vec![]), spec(Container::Wav, Depth::Int16, channels)).is_err());
        }
    }
}
