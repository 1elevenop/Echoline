//! Zero-allocation PCM audio encoding and decoding for VBAN packets.

use crate::{
    AudioPacket, Codec, DataType, HEADER_SIZE, Header, MAX_CHANNELS, MAX_DATA_SIZE, MAX_SAMPLES_PER_PACKET,
    PacketError, StreamName, SubProtocol, encode_raw, sample_rate_index,
};
use echoline_dsp::{CHANNELS, Frame};

/// Maximum frames that fit in one VBAN UDP packet for `channels` and `data_type`.
pub const fn max_frames_per_packet(channels: usize, data_type: DataType) -> Option<usize> {
    if channels == 0 || channels > MAX_CHANNELS {
        return None;
    }
    let Some(bps) = data_type.byte_size() else {
        return None;
    };
    let max_by_bytes = MAX_DATA_SIZE / (channels * bps);
    if max_by_bytes == 0 {
        return None;
    }
    if max_by_bytes < MAX_SAMPLES_PER_PACKET {
        Some(max_by_bytes)
    } else {
        Some(MAX_SAMPLES_PER_PACKET)
    }
}

/// Decodes a validated PCM [`AudioPacket`] into `dst` (up to 8 mixer channels).
/// Unused channels in each [`Frame`] are zeroed, and non-finite float samples are replaced by
/// `0.0` so network input cannot poison DSP filters.
pub fn decode_pcm_into(packet: &AudioPacket<'_>, dst: &mut [Frame]) -> Result<usize, PacketError> {
    if packet.codec != Codec::Pcm {
        return Err(PacketError::UnsupportedCodec(packet.codec as u8));
    }
    if packet.channels == 0 || packet.channels > CHANNELS {
        return Err(PacketError::UnsupportedChannels(packet.channels));
    }
    let bps = packet
        .data_type
        .byte_size()
        .ok_or(PacketError::UnsupportedFormat(packet.data_type as u8))?;
    let expected = packet
        .samples
        .checked_mul(packet.channels)
        .and_then(|n| n.checked_mul(bps))
        .ok_or(PacketError::PayloadLengthMismatch {
            expected: usize::MAX,
            actual: packet.payload.len(),
        })?;
    if expected != packet.payload.len() {
        return Err(PacketError::PayloadLengthMismatch {
            expected,
            actual: packet.payload.len(),
        });
    }
    if dst.len() < packet.samples {
        return Err(PacketError::OutputBufferTooSmall {
            needed: packet.samples,
            available: dst.len(),
        });
    }

    let mut offset = 0;
    for frame in &mut dst[..packet.samples] {
        *frame = [0.0; CHANNELS];
        for ch in &mut frame[..packet.channels] {
            *ch = read_sample(packet.data_type, &packet.payload[offset..offset + bps]);
            offset += bps;
        }
    }
    Ok(packet.samples)
}

/// Encodes `frames` (1..=8 channels) as a VBAN PCM audio packet into `out` and returns the
/// packet byte length.
pub fn encode_pcm_packet(
    stream_name: StreamName,
    sample_rate_hz: u32,
    channels: usize,
    data_type: DataType,
    frame_counter: u32,
    frames: &[Frame],
    out: &mut [u8],
) -> Result<usize, PacketError> {
    if stream_name.is_empty() {
        return Err(PacketError::InvalidStreamName);
    }
    let sr_index = sample_rate_index(sample_rate_hz).ok_or(PacketError::InvalidSampleRate(0))?;
    if channels == 0 || channels > CHANNELS {
        return Err(PacketError::UnsupportedChannels(channels));
    }
    let max_frames =
        max_frames_per_packet(channels, data_type).ok_or(PacketError::UnsupportedFormat(data_type as u8))?;
    if frames.is_empty() || frames.len() > max_frames {
        return Err(PacketError::PayloadLengthMismatch {
            expected: max_frames.min(frames.len().max(1)),
            actual: frames.len(),
        });
    }
    let bps = data_type.byte_size().expect("checked in max_frames_per_packet");
    let payload_len = frames.len() * channels * bps;
    let total = HEADER_SIZE + payload_len;
    if out.len() < total {
        return Err(PacketError::OutputBufferTooSmall {
            needed: total,
            available: out.len(),
        });
    }

    let header = Header {
        sub_protocol: SubProtocol::Audio,
        sr_index,
        format_nbs: (frames.len() - 1) as u8,
        format_nbc: (channels - 1) as u8,
        format_bit: (Codec::Pcm as u8) | (data_type as u8),
        stream_name,
        frame_counter,
    };
    let _ = encode_raw(header, &[], &mut out[..HEADER_SIZE])?;

    let mut offset = HEADER_SIZE;
    for frame in frames {
        for &sample in &frame[..channels] {
            write_sample(data_type, sample, &mut out[offset..offset + bps]);
            offset += bps;
        }
    }
    Ok(total)
}

#[inline]
fn clean_sample(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

#[inline]
fn read_sample(data_type: DataType, bytes: &[u8]) -> f32 {
    match data_type {
        DataType::Byte8 => (i16::from(bytes[0]) - 128) as f32 / 128.0,
        DataType::Int16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0,
        DataType::Int24 => {
            let sign = if (bytes[2] & 0x80) != 0 { 0xFF } else { 0x00 };
            let v = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], sign]);
            v as f32 / 8_388_608.0
        }
        DataType::Int32 => {
            (f64::from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])) / 2_147_483_648.0) as f32
        }
        DataType::Float32 => clean_sample(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        DataType::Float64 => {
            let v = f64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            clean_sample(v as f32)
        }
        DataType::Bits12 | DataType::Bits10 => 0.0,
    }
}

#[inline]
fn write_sample(data_type: DataType, sample: f32, out: &mut [u8]) {
    let x = clean_sample(sample).clamp(-1.0, 1.0);
    match data_type {
        DataType::Byte8 => {
            let v = (x * 127.0).round() as i16 + 128;
            out[0] = v.clamp(0, 255) as u8;
        }
        DataType::Int16 => {
            let v = (x * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16;
            out.copy_from_slice(&v.to_le_bytes());
        }
        DataType::Int24 => {
            let v = (f64::from(x) * 8_388_607.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
            let b = v.to_le_bytes();
            out.copy_from_slice(&b[..3]);
        }
        DataType::Int32 => {
            let v = (f64::from(x) * 2_147_483_647.0)
                .round()
                .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32;
            out.copy_from_slice(&v.to_le_bytes());
        }
        DataType::Float32 => {
            out.copy_from_slice(&clean_sample(sample).to_le_bytes());
        }
        DataType::Float64 => {
            out.copy_from_slice(&f64::from(clean_sample(sample)).to_le_bytes());
        }
        DataType::Bits12 | DataType::Bits10 => {}
    }
}
