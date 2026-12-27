//! Reads WAV, BWF, RF64 and AIFF/AIFF-C audio files.

use echoline_dsp::{CHANNELS, Frame};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    UInt8,
    Int16Le,
    Int16Be,
    Int24Le,
    Int24Be,
    Int32Le,
    Int32Be,
    Float32Le,
    Float32Be,
}

impl Encoding {
    fn bytes(self) -> usize {
        match self {
            Self::UInt8 => 1,
            Self::Int16Le | Self::Int16Be => 2,
            Self::Int24Le | Self::Int24Be => 3,
            Self::Int32Le | Self::Int32Be | Self::Float32Le | Self::Float32Be => 4,
        }
    }
}

pub struct Reader<R: Read + Seek> {
    input: R,
    encoding: Encoding,
    channels: usize,
    rate: u32,
    data_start: u64,
    total_frames: u64,
    pos_frame: u64,
    scratch: Vec<u8>,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg)
}

fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut at = 0;
    while at < buf.len() {
        match r.read(&mut buf[at..])? {
            0 if at == 0 => return Ok(false),
            0 => return Err(io::Error::from(ErrorKind::UnexpectedEof)),
            n => at += n,
        }
    }
    Ok(true)
}

fn read_u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn read_u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn read_u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}
fn read_u16_be(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn read_u32_be(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Decodes an 80-bit IEEE 754 extended float (AIFF sample rate).
fn decode_extended(b: &[u8]) -> u32 {
    let exp = i32::from(u16::from_be_bytes([b[0], b[1]]) & 0x7FFF) - 16383;
    let mant = u64::from_be_bytes(b[2..10].try_into().unwrap());
    if !(0..=31).contains(&exp) || mant == 0 {
        return 0;
    }
    (mant >> (63 - exp)) as u32
}

impl<R: Read + Seek> Reader<R> {
    pub fn open(mut input: R) -> io::Result<Self> {
        input.seek(SeekFrom::Start(0))?;
        let mut head = [0u8; 12];
        input.read_exact(&mut head)?;
        match (&head[0..4], &head[8..12]) {
            (b"RIFF" | b"RF64", b"WAVE") => Self::open_wav(input, &head[0..4] == b"RF64"),
            (b"FORM", b"AIFF" | b"AIFC") => Self::open_aiff(input, &head[8..12] == b"AIFC"),
            _ => Err(bad("not a WAV or AIFF file")),
        }
    }

    fn open_wav(mut input: R, rf64: bool) -> io::Result<Self> {
        let mut ds64_data_len: Option<u64> = None;
        let mut fmt: Option<(Encoding, usize, u32, usize)> = None;
        let mut data: Option<(u64, u64)> = None;

        let mut hdr = [0u8; 8];
        while read_exact_or_eof(&mut input, &mut hdr)? {
            let id = &hdr[0..4];
            let size = u64::from(read_u32_le(&hdr[4..8]));
            let pos = input.stream_position()?;
            match id {
                b"ds64" => {
                    if size < 24 {
                        return Err(bad("short ds64 chunk"));
                    }
                    let mut buf = [0u8; 24];
                    input.read_exact(&mut buf)?;
                    ds64_data_len = Some(read_u64_le(&buf[8..16]));
                    input.seek(SeekFrom::Start(pos + size + (size % 2)))?;
                }
                b"fmt " => {
                    if !(16..=4096).contains(&size) {
                        return Err(bad("invalid fmt chunk"));
                    }
                    let mut buf = vec![0u8; size as usize];
                    input.read_exact(&mut buf)?;
                    let tag = read_u16_le(&buf[0..2]);
                    let channels = usize::from(read_u16_le(&buf[2..4]));
                    let rate = read_u32_le(&buf[4..8]);
                    let block_align = usize::from(read_u16_le(&buf[12..14]));
                    let bits = read_u16_le(&buf[14..16]);
                    let format_tag = if tag == 0xFFFE && buf.len() >= 40 {
                        read_u16_le(&buf[24..26])
                    } else {
                        tag
                    };
                    let encoding = match (format_tag, bits) {
                        (1, 8) => Encoding::UInt8,
                        (1, 16) => Encoding::Int16Le,
                        (1, 24) => Encoding::Int24Le,
                        (1, 32) => Encoding::Int32Le,
                        (3, 32) => Encoding::Float32Le,
                        _ => return Err(bad("unsupported WAV encoding")),
                    };
                    if !(1..=CHANNELS).contains(&channels) || rate == 0 || block_align != channels * encoding.bytes() {
                        return Err(bad("unsupported WAV format"));
                    }
                    fmt = Some((encoding, channels, rate, block_align));
                    input.seek(SeekFrom::Start(pos + size + (size % 2)))?;
                }
                b"data" => {
                    let len = if rf64 && size == u64::from(u32::MAX) {
                        ds64_data_len.ok_or_else(|| bad("RF64 missing ds64"))?
                    } else {
                        size
                    };
                    data = Some((pos, len));
                    break;
                }
                _ => {
                    input.seek(SeekFrom::Start(pos + size + (size % 2)))?;
                }
            }
        }

        let (encoding, channels, rate, block_align) = fmt.ok_or_else(|| bad("WAV missing fmt"))?;
        let (data_start, data_len) = data.ok_or_else(|| bad("WAV missing data"))?;
        let file_len = input.seek(SeekFrom::End(0))?;
        let avail = file_len.saturating_sub(data_start).min(data_len);
        let total_frames = avail / block_align as u64;
        input.seek(SeekFrom::Start(data_start))?;
        Ok(Self {
            input,
            encoding,
            channels,
            rate,
            data_start,
            total_frames,
            pos_frame: 0,
            scratch: Vec::new(),
        })
    }

    fn open_aiff(mut input: R, aifc: bool) -> io::Result<Self> {
        let mut comm: Option<(Encoding, usize, u32, u64)> = None;
        let mut ssnd: Option<(u64, u64)> = None;

        let mut hdr = [0u8; 8];
        while read_exact_or_eof(&mut input, &mut hdr)? {
            let id = &hdr[0..4];
            let size = u64::from(read_u32_be(&hdr[4..8]));
            let pos = input.stream_position()?;
            match id {
                b"COMM" => {
                    if !(18..=4096).contains(&size) {
                        return Err(bad("invalid COMM chunk"));
                    }
                    let mut buf = vec![0u8; size as usize];
                    input.read_exact(&mut buf)?;
                    let channels = usize::from(read_u16_be(&buf[0..2]));
                    let frames = u64::from(read_u32_be(&buf[2..6]));
                    let bits = read_u16_be(&buf[6..8]);
                    let rate = decode_extended(&buf[8..18]);
                    let comp = if aifc && buf.len() >= 22 { &buf[18..22] } else { b"NONE" };
                    let encoding = match (comp, bits) {
                        (b"NONE" | b"twos", 16) => Encoding::Int16Be,
                        (b"NONE" | b"twos", 24) => Encoding::Int24Be,
                        (b"NONE" | b"twos", 32) => Encoding::Int32Be,
                        (b"sowt", 16) => Encoding::Int16Le,
                        (b"sowt", 24) => Encoding::Int24Le,
                        (b"sowt", 32) => Encoding::Int32Le,
                        (b"fl32" | b"FL32", 32) => Encoding::Float32Be,
                        _ => return Err(bad("unsupported AIFF encoding")),
                    };
                    if !(1..=CHANNELS).contains(&channels) || rate == 0 {
                        return Err(bad("unsupported AIFF format"));
                    }
                    comm = Some((encoding, channels, rate, frames));
                    input.seek(SeekFrom::Start(pos + size + (size % 2)))?;
                }
                b"SSND" => {
                    if size < 8 {
                        return Err(bad("invalid SSND chunk"));
                    }
                    let mut pre = [0u8; 8];
                    input.read_exact(&mut pre)?;
                    let offset = u64::from(read_u32_be(&pre[0..4]));
                    ssnd = Some((pos + 8 + offset, size.saturating_sub(8 + offset)));
                    break;
                }
                _ => {
                    input.seek(SeekFrom::Start(pos + size + (size % 2)))?;
                }
            }
        }

        let (encoding, channels, rate, comm_frames) = comm.ok_or_else(|| bad("AIFF missing COMM"))?;
        let (data_start, ssnd_len) = ssnd.ok_or_else(|| bad("AIFF missing SSND"))?;
        let file_len = input.seek(SeekFrom::End(0))?;
        let avail = file_len.saturating_sub(data_start).min(ssnd_len);
        let frame_bytes = (channels * encoding.bytes()) as u64;
        let total_frames = comm_frames.min(avail / frame_bytes);
        input.seek(SeekFrom::Start(data_start))?;
        Ok(Self {
            input,
            encoding,
            channels,
            rate,
            data_start,
            total_frames,
            pos_frame: 0,
            scratch: Vec::new(),
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u64 {
        self.total_frames
    }

    pub fn position(&self) -> u64 {
        self.pos_frame
    }

    pub fn seek(&mut self, frame: u64) -> io::Result<()> {
        let frame = frame.min(self.total_frames);
        let byte_off = frame * (self.channels * self.encoding.bytes()) as u64;
        self.input.seek(SeekFrom::Start(self.data_start + byte_off))?;
        self.pos_frame = frame;
        Ok(())
    }

    pub fn read(&mut self, out: &mut [Frame]) -> io::Result<usize> {
        let left = (self.total_frames - self.pos_frame) as usize;
        let n = out.len().min(left);
        if n == 0 {
            return Ok(0);
        }
        let sample_bytes = self.encoding.bytes();
        let frame_bytes = self.channels * sample_bytes;
        let need = n * frame_bytes;
        self.scratch.resize(need, 0);
        self.input.read_exact(&mut self.scratch[..need])?;
        self.pos_frame += n as u64;

        for (frame, raw) in out[..n].iter_mut().zip(self.scratch.chunks_exact(frame_bytes)) {
            *frame = [0.0; CHANNELS];
            for (dst, s) in frame[..self.channels].iter_mut().zip(raw.chunks_exact(sample_bytes)) {
                *dst = decode_sample(self.encoding, s);
            }
        }
        Ok(n)
    }
}

fn decode_sample(enc: Encoding, s: &[u8]) -> f32 {
    match enc {
        Encoding::UInt8 => (f32::from(s[0]) - 128.0) / 128.0,
        Encoding::Int16Le => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
        Encoding::Int16Be => f32::from(i16::from_be_bytes([s[0], s[1]])) / 32768.0,
        Encoding::Int24Le => (i32::from_le_bytes([0, s[0], s[1], s[2]]) as f64 / 2f64.powi(31)) as f32,
        Encoding::Int24Be => (i32::from_le_bytes([0, s[2], s[1], s[0]]) as f64 / 2f64.powi(31)) as f32,
        Encoding::Int32Le => (i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2f64.powi(31)) as f32,
        Encoding::Int32Be => (i32::from_be_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2f64.powi(31)) as f32,
        Encoding::Float32Le => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        Encoding::Float32Be => f32::from_be_bytes([s[0], s[1], s[2], s[3]]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Container, Depth, Production, Spec, Writer};
    use echoline_testkit::noise;
    use std::io::Cursor;

    #[test]
    fn reads_every_written_format_and_seeks() {
        let x: Vec<Frame> = noise(9, 0.8, 1001 * CHANNELS)
            .chunks(CHANNELS)
            .map(|c| c.try_into().unwrap())
            .collect();
        for container in [Container::Wav, Container::Bwf, Container::Aiff] {
            for (depth, tol) in [
                (Depth::Int16, 0.5 / 32768.0),
                (Depth::Int24, 0.51 / 8_388_608.0),
                (Depth::Float32, 0.0),
            ] {
                for channels in [1, 2, 6, 8] {
                    let spec = Spec {
                        container,
                        depth,
                        channels,
                        rate: 44100,
                        production: Production::default(),
                    };
                    let mut w = Writer::new(Cursor::new(vec![]), spec).unwrap();
                    if container == Container::Bwf {
                        w.wav_limit = 500;
                    }
                    w.write(&x).unwrap();
                    let bytes = w.finish().unwrap().into_inner();

                    let mut r = Reader::open(Cursor::new(bytes)).unwrap();
                    assert_eq!(r.rate(), 44100);
                    assert_eq!(r.channels(), channels);
                    assert_eq!(r.frames(), 1001);

                    let mut got = vec![[0.0; CHANNELS]; 1200];
                    assert_eq!(r.read(&mut got).unwrap(), 1001);
                    assert_eq!(r.read(&mut got[..10]).unwrap(), 0);
                    for (g, want) in got[..1001].iter().zip(&x) {
                        for c in 0..channels {
                            assert!((g[c] - want[c]).abs() <= tol, "{container:?} {depth:?} ch={channels}");
                        }
                        for c in channels..CHANNELS {
                            assert_eq!(g[c], 0.0);
                        }
                    }

                    r.seek(500).unwrap();
                    assert_eq!(r.position(), 500);
                    let mut tail = vec![[0.0; CHANNELS]; 501];
                    assert_eq!(r.read(&mut tail).unwrap(), 501);
                    assert!((tail[0][0] - x[500][0]).abs() <= tol);
                }
            }
        }
    }
}
