//! Clean-room VBAN (VB-Audio Network) protocol parser and encoder from the public
//! specification (UDP port 6980, 28-byte header, up to 1436 payload bytes).
//!
//! Parsing borrows the UDP datagram and encoding writes into a caller-supplied buffer, so both
//! run without heap allocation. Untrusted packets are validated strictly before samples or text
//! are read.

#![forbid(unsafe_code)]

pub mod audio;

use std::fmt;

pub const MAGIC: [u8; 4] = *b"VBAN";
pub const DEFAULT_PORT: u16 = 6980;
pub const HEADER_SIZE: usize = 28;
pub const MAX_DATA_SIZE: usize = 1436;
pub const MAX_PACKET_SIZE: usize = HEADER_SIZE + MAX_DATA_SIZE;
pub const STREAM_NAME_LEN: usize = 16;
pub const MAX_SAMPLES_PER_PACKET: usize = 256;
pub const MAX_CHANNELS: usize = 256;

/// Sample rates defined by the VBAN specification (`format_SR` bits 0..5).
pub const SAMPLE_RATES: [u32; 21] = [
    6_000, 12_000, 24_000, 48_000, 96_000, 192_000, 384_000, 8_000, 16_000, 32_000, 64_000, 128_000, 256_000, 512_000,
    11_025, 22_050, 44_100, 88_200, 176_400, 352_800, 705_600,
];

/// Serial/MIDI baud rates defined by the VBAN specification (`format_SR` bits 0..5).
pub const BAUD_RATES: [u32; 25] = [
    0, 110, 150, 300, 600, 1_200, 2_400, 4_800, 9_600, 14_400, 19_200, 31_250, 38_400, 57_600, 115_200, 128_000,
    230_400, 250_000, 256_000, 460_800, 921_600, 1_000_000, 1_500_000, 2_000_000, 3_000_000,
];

pub fn sample_rate(index: u8) -> Option<u32> {
    SAMPLE_RATES.get(usize::from(index)).copied()
}

pub fn sample_rate_index(rate: u32) -> Option<u8> {
    SAMPLE_RATES.iter().position(|&r| r == rate).map(|i| i as u8)
}

pub fn baud_rate(index: u8) -> Option<u32> {
    BAUD_RATES.get(usize::from(index)).copied()
}

pub fn baud_rate_index(bps: u32) -> Option<u8> {
    BAUD_RATES.iter().position(|&b| b == bps).map(|i| i as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SubProtocol {
    Audio = 0x00,
    Serial = 0x20,
    Text = 0x40,
    Service = 0x60,
}

impl SubProtocol {
    fn from_sr_byte(b: u8) -> Result<Self, PacketError> {
        match b & 0xE0 {
            0x00 => Ok(Self::Audio),
            0x20 => Ok(Self::Serial),
            0x40 => Ok(Self::Text),
            0x60 => Ok(Self::Service),
            other => Err(PacketError::UnsupportedProtocol(other)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DataType {
    Byte8 = 0,
    Int16 = 1,
    Int24 = 2,
    Int32 = 3,
    Float32 = 4,
    Float64 = 5,
    Bits12 = 6,
    Bits10 = 7,
}

impl DataType {
    pub fn from_format_byte(b: u8) -> Self {
        match b & 0x07 {
            0 => Self::Byte8,
            1 => Self::Int16,
            2 => Self::Int24,
            3 => Self::Int32,
            4 => Self::Float32,
            5 => Self::Float64,
            6 => Self::Bits12,
            7 => Self::Bits10,
            _ => unreachable!(),
        }
    }

    /// Bytes per single sample in one channel for byte-aligned PCM formats.
    pub const fn byte_size(self) -> Option<usize> {
        match self {
            Self::Byte8 => Some(1),
            Self::Int16 => Some(2),
            Self::Int24 => Some(3),
            Self::Int32 | Self::Float32 => Some(4),
            Self::Float64 => Some(8),
            Self::Bits12 | Self::Bits10 => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Codec {
    Pcm = 0x00,
    Vbca = 0x10,
    Vbcv = 0x20,
    User = 0xF0,
}

impl Codec {
    fn from_format_byte(b: u8) -> Result<Self, PacketError> {
        match b & 0xF0 {
            0x00 => Ok(Self::Pcm),
            0x10 => Ok(Self::Vbca),
            0x20 => Ok(Self::Vbcv),
            0xF0 => Ok(Self::User),
            other => Err(PacketError::UnsupportedCodec(other)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SerialKind {
    Generic = 0x00,
    Midi = 0x10,
}

impl SerialKind {
    fn from_format_byte(b: u8) -> Result<Self, PacketError> {
        match b & 0xF0 {
            0x00 => Ok(Self::Generic),
            0x10 => Ok(Self::Midi),
            other => Err(PacketError::UnsupportedFormat(other)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TextEncoding {
    Ascii = 0x00,
    Utf8 = 0x10,
}

impl TextEncoding {
    fn from_format_byte(b: u8) -> Result<Self, PacketError> {
        match b & 0xF0 {
            0x00 => Ok(Self::Ascii),
            0x10 => Ok(Self::Utf8),
            other => Err(PacketError::UnsupportedFormat(other)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceKind {
    Identification,
    ChatUtf8,
    RtPacketRegister,
    RtPacket,
    Other(u8),
}

impl ServiceKind {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Identification,
            1 => Self::ChatUtf8,
            32 => Self::RtPacketRegister,
            33 => Self::RtPacket,
            other => Self::Other(other),
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Identification => 0,
            Self::ChatUtf8 => 1,
            Self::RtPacketRegister => 32,
            Self::RtPacket => 33,
            Self::Other(v) => v,
        }
    }
}

/// A 16-byte NUL-padded printable ASCII stream name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct StreamName {
    raw: [u8; STREAM_NAME_LEN],
    len: u8,
}

impl StreamName {
    /// Creates a non-empty stream name of 1..=16 printable ASCII bytes (`0x20..=0x7E`).
    pub fn new(name: &str) -> Result<Self, PacketError> {
        let bytes = name.as_bytes();
        if bytes.is_empty() || bytes.len() > STREAM_NAME_LEN {
            return Err(PacketError::InvalidStreamName);
        }
        if !bytes.iter().all(|&b| (0x20..=0x7E).contains(&b)) {
            return Err(PacketError::InvalidStreamName);
        }
        let mut raw = [0u8; STREAM_NAME_LEN];
        raw[..bytes.len()].copy_from_slice(bytes);
        Ok(Self {
            raw,
            len: bytes.len() as u8,
        })
    }

    /// Parses a wire stream name up to the first NUL byte. An empty name is allowed on the wire
    /// (for example in service discovery requests).
    pub fn from_wire(bytes: [u8; STREAM_NAME_LEN]) -> Result<Self, PacketError> {
        let len = bytes.iter().position(|&b| b == 0).unwrap_or(STREAM_NAME_LEN);
        if !bytes[..len].iter().all(|&b| (0x20..=0x7E).contains(&b)) {
            return Err(PacketError::InvalidStreamName);
        }
        let mut raw = [0u8; STREAM_NAME_LEN];
        raw[..len].copy_from_slice(&bytes[..len]);
        Ok(Self { raw, len: len as u8 })
    }

    pub fn as_str(&self) -> &str {
        // SAFETY-free: every byte in `raw[..len]` is verified printable ASCII.
        std::str::from_utf8(&self.raw[..usize::from(self.len)]).expect("ASCII is UTF-8")
    }

    pub fn as_wire(&self) -> &[u8; STREAM_NAME_LEN] {
        &self.raw
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Debug for StreamName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("StreamName").field(&self.as_str()).finish()
    }
}

impl fmt::Display for StreamName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub sub_protocol: SubProtocol,
    /// Lower 5 bits of `format_SR` (`0..=31`).
    pub sr_index: u8,
    pub format_nbs: u8,
    pub format_nbc: u8,
    pub format_bit: u8,
    pub stream_name: StreamName,
    pub frame_counter: u32,
}

impl Header {
    pub fn decode(bytes: &[u8]) -> Result<Self, PacketError> {
        if bytes.len() < HEADER_SIZE {
            return Err(PacketError::TooShort(bytes.len()));
        }
        if bytes[..4] != MAGIC {
            return Err(PacketError::BadMagic);
        }
        let sub_protocol = SubProtocol::from_sr_byte(bytes[4])?;
        let sr_index = bytes[4] & 0x1F;
        let name_bytes: [u8; STREAM_NAME_LEN] = bytes[8..24].try_into().expect("16 bytes");
        let stream_name = StreamName::from_wire(name_bytes)?;
        let frame_counter = u32::from_le_bytes(bytes[24..28].try_into().expect("4 bytes"));
        Ok(Self {
            sub_protocol,
            sr_index,
            format_nbs: bytes[5],
            format_nbc: bytes[6],
            format_bit: bytes[7],
            stream_name,
            frame_counter,
        })
    }

    pub fn encode(&self, out: &mut [u8; HEADER_SIZE]) {
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = (self.sub_protocol as u8) | (self.sr_index & 0x1F);
        out[5] = self.format_nbs;
        out[6] = self.format_nbc;
        out[7] = self.format_bit;
        out[8..24].copy_from_slice(self.stream_name.as_wire());
        out[24..28].copy_from_slice(&self.frame_counter.to_le_bytes());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioPacket<'a> {
    pub sample_rate: u32,
    pub samples: usize,
    pub channels: usize,
    pub data_type: DataType,
    pub codec: Codec,
    pub stream_name: StreamName,
    pub frame_counter: u32,
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialPacket<'a> {
    pub baud_rate: u32,
    pub kind: SerialKind,
    pub channel: u8,
    pub stream_name: StreamName,
    pub frame_counter: u32,
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextPacket<'a> {
    pub baud_rate: u32,
    pub encoding: TextEncoding,
    pub channel: u8,
    pub stream_name: StreamName,
    pub frame_counter: u32,
    pub text: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServicePacket<'a> {
    pub service: ServiceKind,
    pub function: u8,
    pub data_type: u8,
    pub stream_name: StreamName,
    pub frame_counter: u32,
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packet<'a> {
    Audio(AudioPacket<'a>),
    Serial(SerialPacket<'a>),
    Text(TextPacket<'a>),
    Service(ServicePacket<'a>),
}

impl<'a> Packet<'a> {
    /// Parses and validates one complete VBAN UDP datagram without heap allocation.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, PacketError> {
        if datagram.len() < HEADER_SIZE {
            return Err(PacketError::TooShort(datagram.len()));
        }
        if datagram.len() > MAX_PACKET_SIZE {
            return Err(PacketError::TooLarge(datagram.len()));
        }
        let header = Header::decode(&datagram[..HEADER_SIZE])?;
        let payload = &datagram[HEADER_SIZE..];

        match header.sub_protocol {
            SubProtocol::Audio => {
                if header.stream_name.is_empty() {
                    return Err(PacketError::InvalidStreamName);
                }
                let sample_rate =
                    sample_rate(header.sr_index).ok_or(PacketError::InvalidSampleRate(header.sr_index))?;
                if (header.format_bit & 0x08) != 0 {
                    return Err(PacketError::UnsupportedFormat(header.format_bit));
                }
                let codec = Codec::from_format_byte(header.format_bit)?;
                let data_type = DataType::from_format_byte(header.format_bit);
                let samples = usize::from(header.format_nbs) + 1;
                let channels = usize::from(header.format_nbc) + 1;

                if codec == Codec::Pcm
                    && let Some(bps) = data_type.byte_size()
                {
                    let expected = samples.checked_mul(channels).and_then(|n| n.checked_mul(bps)).ok_or(
                        PacketError::PayloadLengthMismatch {
                            expected: usize::MAX,
                            actual: payload.len(),
                        },
                    )?;
                    if expected != payload.len() {
                        return Err(PacketError::PayloadLengthMismatch {
                            expected,
                            actual: payload.len(),
                        });
                    }
                }
                Ok(Self::Audio(AudioPacket {
                    sample_rate,
                    samples,
                    channels,
                    data_type,
                    codec,
                    stream_name: header.stream_name,
                    frame_counter: header.frame_counter,
                    payload,
                }))
            }
            SubProtocol::Serial => {
                if header.stream_name.is_empty() {
                    return Err(PacketError::InvalidStreamName);
                }
                let baud_rate = baud_rate(header.sr_index).ok_or(PacketError::InvalidBaudRate(header.sr_index))?;
                if (header.format_bit & 0x0F) != DataType::Byte8 as u8 {
                    return Err(PacketError::UnsupportedFormat(header.format_bit));
                }
                let kind = SerialKind::from_format_byte(header.format_bit)?;
                Ok(Self::Serial(SerialPacket {
                    baud_rate,
                    kind,
                    channel: header.format_nbc,
                    stream_name: header.stream_name,
                    frame_counter: header.frame_counter,
                    payload,
                }))
            }
            SubProtocol::Text => {
                if header.stream_name.is_empty() {
                    return Err(PacketError::InvalidStreamName);
                }
                let baud_rate = baud_rate(header.sr_index).ok_or(PacketError::InvalidBaudRate(header.sr_index))?;
                if (header.format_bit & 0x0F) != DataType::Byte8 as u8 {
                    return Err(PacketError::UnsupportedFormat(header.format_bit));
                }
                let encoding = TextEncoding::from_format_byte(header.format_bit)?;
                if encoding == TextEncoding::Ascii && !payload.is_ascii() {
                    return Err(PacketError::InvalidText);
                }
                let text = std::str::from_utf8(payload).map_err(|_| PacketError::InvalidText)?;
                Ok(Self::Text(TextPacket {
                    baud_rate,
                    encoding,
                    channel: header.format_nbc,
                    stream_name: header.stream_name,
                    frame_counter: header.frame_counter,
                    text,
                }))
            }
            SubProtocol::Service => Ok(Self::Service(ServicePacket {
                service: ServiceKind::from_u8(header.format_nbs),
                function: header.format_nbc,
                data_type: header.format_bit,
                stream_name: header.stream_name,
                frame_counter: header.frame_counter,
                payload,
            })),
        }
    }
}

/// Encodes a serial/MIDI packet into `out` and returns the packet byte length.
pub fn encode_serial_packet(
    stream_name: StreamName,
    baud_rate_bps: u32,
    kind: SerialKind,
    channel: u8,
    frame_counter: u32,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, PacketError> {
    if stream_name.is_empty() {
        return Err(PacketError::InvalidStreamName);
    }
    let sr_index = baud_rate_index(baud_rate_bps).ok_or(PacketError::InvalidBaudRate(0))?;
    encode_raw(
        Header {
            sub_protocol: SubProtocol::Serial,
            sr_index,
            format_nbs: 0,
            format_nbc: channel,
            format_bit: (kind as u8) | (DataType::Byte8 as u8),
            stream_name,
            frame_counter,
        },
        payload,
        out,
    )
}

/// Encodes a text command packet into `out` and returns the packet byte length.
pub fn encode_text_packet(
    stream_name: StreamName,
    baud_rate_bps: u32,
    encoding: TextEncoding,
    channel: u8,
    frame_counter: u32,
    text: &str,
    out: &mut [u8],
) -> Result<usize, PacketError> {
    if stream_name.is_empty() {
        return Err(PacketError::InvalidStreamName);
    }
    if encoding == TextEncoding::Ascii && !text.is_ascii() {
        return Err(PacketError::InvalidText);
    }
    let sr_index = baud_rate_index(baud_rate_bps).ok_or(PacketError::InvalidBaudRate(0))?;
    encode_raw(
        Header {
            sub_protocol: SubProtocol::Text,
            sr_index,
            format_nbs: 0,
            format_nbc: channel,
            format_bit: (encoding as u8) | (DataType::Byte8 as u8),
            stream_name,
            frame_counter,
        },
        text.as_bytes(),
        out,
    )
}

/// Encodes a service packet into `out` and returns the packet byte length.
pub fn encode_service_packet(
    stream_name: StreamName,
    service: ServiceKind,
    function: u8,
    data_type: u8,
    frame_counter: u32,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, PacketError> {
    encode_raw(
        Header {
            sub_protocol: SubProtocol::Service,
            sr_index: 0,
            format_nbs: service.as_u8(),
            format_nbc: function,
            format_bit: data_type,
            stream_name,
            frame_counter,
        },
        payload,
        out,
    )
}

pub(crate) fn encode_raw(header: Header, payload: &[u8], out: &mut [u8]) -> Result<usize, PacketError> {
    if payload.len() > MAX_DATA_SIZE {
        return Err(PacketError::TooLarge(HEADER_SIZE + payload.len()));
    }
    let total = HEADER_SIZE + payload.len();
    if out.len() < total {
        return Err(PacketError::OutputBufferTooSmall {
            needed: total,
            available: out.len(),
        });
    }
    let hdr_buf: &mut [u8; HEADER_SIZE] = (&mut out[..HEADER_SIZE]).try_into().expect("header size");
    header.encode(hdr_buf);
    out[HEADER_SIZE..total].copy_from_slice(payload);
    Ok(total)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketError {
    TooShort(usize),
    TooLarge(usize),
    BadMagic,
    UnsupportedProtocol(u8),
    UnsupportedCodec(u8),
    UnsupportedFormat(u8),
    UnsupportedChannels(usize),
    InvalidSampleRate(u8),
    InvalidBaudRate(u8),
    InvalidStreamName,
    InvalidText,
    PayloadLengthMismatch { expected: usize, actual: usize },
    OutputBufferTooSmall { needed: usize, available: usize },
}

impl fmt::Display for PacketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort(n) => write!(f, "VBAN packet too short ({n} bytes)"),
            Self::TooLarge(n) => write!(f, "VBAN packet too large ({n} bytes, max {MAX_PACKET_SIZE})"),
            Self::BadMagic => write!(f, "missing VBAN header magic"),
            Self::UnsupportedProtocol(p) => write!(f, "unsupported VBAN sub-protocol 0x{p:02X}"),
            Self::UnsupportedCodec(c) => write!(f, "unsupported VBAN codec 0x{c:02X}"),
            Self::UnsupportedFormat(v) => write!(f, "unsupported VBAN format flags 0x{v:02X}"),
            Self::UnsupportedChannels(c) => write!(f, "unsupported VBAN channel count {c}"),
            Self::InvalidSampleRate(i) => write!(f, "invalid VBAN sample rate index {i}"),
            Self::InvalidBaudRate(i) => write!(f, "invalid VBAN baud rate index {i}"),
            Self::InvalidStreamName => write!(f, "invalid VBAN stream name"),
            Self::InvalidText => write!(f, "invalid text payload in VBAN packet"),
            Self::PayloadLengthMismatch { expected, actual } => {
                write!(f, "VBAN payload size {actual} does not match expected {expected}")
            }
            Self::OutputBufferTooSmall { needed, available } => {
                write!(f, "output buffer too small ({available} bytes, need {needed})")
            }
        }
    }
}

impl std::error::Error for PacketError {}
