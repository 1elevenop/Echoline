//! Unit, round-trip, no-allocation, and fuzz tests for the VBAN protocol codec.

use echoline_dsp::Frame;
use echoline_testkit::{CheckedAlloc, no_alloc};
use echoline_vban::audio::{decode_pcm_into, encode_pcm_packet, max_frames_per_packet};
use echoline_vban::{
    BAUD_RATES, Codec, DEFAULT_PORT, DataType, HEADER_SIZE, MAX_DATA_SIZE, MAX_PACKET_SIZE, Packet, PacketError,
    SAMPLE_RATES, SerialKind, ServiceKind, StreamName, TextEncoding, encode_serial_packet, encode_service_packet,
    encode_text_packet,
};

#[global_allocator]
static A: CheckedAlloc = CheckedAlloc;

/// Deterministic PRNG (xorshift64*) so fuzz tests are reproducible across platforms.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    fn fill(&mut self, buf: &mut [u8]) {
        for b in buf {
            *b = (self.next_u64() >> 32) as u8;
        }
    }
}

#[test]
fn constants_match_public_spec() {
    assert_eq!(DEFAULT_PORT, 6980);
    assert_eq!(HEADER_SIZE, 28);
    assert_eq!(MAX_DATA_SIZE, 1436);
    assert_eq!(MAX_PACKET_SIZE, 1464);
    assert_eq!(SAMPLE_RATES[3], 48_000);
    assert_eq!(SAMPLE_RATES[4], 96_000);
    assert_eq!(SAMPLE_RATES[14], 11_025);
    assert_eq!(SAMPLE_RATES[16], 44_100);
    assert_eq!(BAUD_RATES[11], 31_250);
}

#[test]
fn stream_name_validation() {
    assert!(StreamName::new("").is_err());
    assert!(StreamName::new("Stream1").is_ok());
    assert!(StreamName::new("1234567890123456").is_ok());
    assert!(StreamName::new("12345678901234567").is_err());
    assert!(StreamName::new("bad\nname").is_err());
    assert!(StreamName::new("bad\0name").is_err());
    assert!(StreamName::new("café").is_err());

    let mut wire = [0u8; 16];
    wire[..4].copy_from_slice(b"Mix1");
    wire[5] = b'x'; // ignored after first NUL
    let parsed = StreamName::from_wire(wire).unwrap();
    assert_eq!(parsed.as_str(), "Mix1");
}

#[test]
fn audio_round_trip_all_pcm_formats_and_rates() {
    let name = StreamName::new("Echoline1").unwrap();
    let mut pkt = [0u8; MAX_PACKET_SIZE];
    let mut decoded = [[0.0f32; 8]; 256];

    let formats = [
        (DataType::Byte8, 0.02),
        (DataType::Int16, 1e-4),
        (DataType::Int24, 1e-6),
        (DataType::Int32, 1e-7),
        (DataType::Float32, 0.0),
        (DataType::Float64, 1e-7),
    ];

    for (rate_idx, &rate) in SAMPLE_RATES.iter().enumerate() {
        for channels in [1, 2, 4, 6, 8] {
            for (dtype, tol) in formats {
                let max_n = max_frames_per_packet(channels, dtype).unwrap();
                let count = (rate_idx % max_n).max(1);
                let mut src = Vec::with_capacity(count);
                for n in 0..count {
                    let mut f: Frame = [0.0; 8];
                    for (c, slot) in f.iter_mut().enumerate().take(channels) {
                        *slot = (((n * 17 + c * 31) % 200) as f32 / 100.0 - 1.0) * 0.75;
                    }
                    src.push(f);
                }

                let len = encode_pcm_packet(name, rate, channels, dtype, rate_idx as u32, &src, &mut pkt).unwrap();
                assert!(len <= MAX_PACKET_SIZE);

                let Packet::Audio(audio) = Packet::parse(&pkt[..len]).unwrap() else {
                    panic!("expected audio packet");
                };
                assert_eq!(audio.sample_rate, rate);
                assert_eq!(audio.samples, count);
                assert_eq!(audio.channels, channels);
                assert_eq!(audio.data_type, dtype);
                assert_eq!(audio.codec, Codec::Pcm);
                assert_eq!(audio.stream_name, name);
                assert_eq!(audio.frame_counter, rate_idx as u32);

                let n = decode_pcm_into(&audio, &mut decoded).unwrap();
                assert_eq!(n, count);
                for (i, (want, got)) in src.iter().zip(&decoded[..n]).enumerate() {
                    for ch in 0..channels {
                        assert!(
                            (want[ch] - got[ch]).abs() <= tol,
                            "mismatch rate={rate} ch={channels} {dtype:?} frame={i} ch={ch}: {} vs {}",
                            want[ch],
                            got[ch]
                        );
                    }
                    for ch in channels..8 {
                        assert_eq!(got[ch], 0.0);
                    }
                }
            }
        }
    }
}

#[test]
fn audio_codec_never_allocates() {
    let name = StreamName::new("NoAlloc").unwrap();
    let src = [[0.25f32, -0.5, 0.125, -0.25, 0.0, 0.75, -0.75, 0.5]; 64];
    let mut pkt = [0u8; MAX_PACKET_SIZE];
    let mut decoded = [[0.0f32; 8]; 64];

    no_alloc(|| {
        let len = encode_pcm_packet(name, 48_000, 4, DataType::Float32, 42, &src, &mut pkt).unwrap();
        let Packet::Audio(audio) = Packet::parse(&pkt[..len]).unwrap() else {
            panic!("expected audio");
        };
        let n = decode_pcm_into(&audio, &mut decoded).unwrap();
        assert_eq!(n, 64);
    });
}

#[test]
fn non_finite_float_samples_are_zeroed() {
    let name = StreamName::new("Sanitize").unwrap();
    let src = [[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5, 0.0, 0.0, 0.0, 0.0]];
    let mut pkt = [0u8; MAX_PACKET_SIZE];
    let len = encode_pcm_packet(name, 48_000, 4, DataType::Float32, 1, &src, &mut pkt).unwrap();
    // Also inject raw NaN bytes directly on the wire to test untrusted decoder behavior.
    pkt[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    pkt[HEADER_SIZE + 4..HEADER_SIZE + 8].copy_from_slice(&f32::INFINITY.to_le_bytes());

    let Packet::Audio(audio) = Packet::parse(&pkt[..len]).unwrap() else {
        panic!("expected audio");
    };
    let mut out = [[99.0f32; 8]; 1];
    decode_pcm_into(&audio, &mut out).unwrap();
    assert_eq!(out[0][0], 0.0);
    assert_eq!(out[0][1], 0.0);
    assert_eq!(out[0][2], 0.0);
    assert_eq!(out[0][3], 0.5);
}

#[test]
fn serial_text_and_service_round_trip() {
    let name = StreamName::new("Ctrl1").unwrap();
    let mut pkt = [0u8; MAX_PACKET_SIZE];

    let midi = [0x90u8, 60, 100];
    let len = encode_serial_packet(name, 31_250, SerialKind::Midi, 0, 7, &midi, &mut pkt).unwrap();
    let Packet::Serial(s) = Packet::parse(&pkt[..len]).unwrap() else {
        panic!("expected serial");
    };
    assert_eq!(s.baud_rate, 31_250);
    assert_eq!(s.kind, SerialKind::Midi);
    assert_eq!(s.payload, &midi);

    let cmd = "Strip[0].Gain=-6.0;";
    let len = encode_text_packet(name, 256_000, TextEncoding::Utf8, 0, 8, cmd, &mut pkt).unwrap();
    let Packet::Text(t) = Packet::parse(&pkt[..len]).unwrap() else {
        panic!("expected text");
    };
    assert_eq!(t.encoding, TextEncoding::Utf8);
    assert_eq!(t.text, cmd);
    assert_eq!(
        encode_text_packet(name, 256_000, TextEncoding::Ascii, 0, 8, "é", &mut pkt),
        Err(PacketError::InvalidText)
    );

    let empty = StreamName::from_wire([0; 16]).unwrap();
    let len = encode_service_packet(empty, ServiceKind::Identification, 0, 0, 9, b"ping", &mut pkt).unwrap();
    let Packet::Service(svc) = Packet::parse(&pkt[..len]).unwrap() else {
        panic!("expected service");
    };
    assert_eq!(svc.service, ServiceKind::Identification);
    assert_eq!(svc.payload, b"ping");
}

#[test]
fn rejects_boundary_and_malformed_packets() {
    let name = StreamName::new("Test").unwrap();
    let mut pkt = [0u8; MAX_PACKET_SIZE + 16];
    assert!(matches!(Packet::parse(&pkt[..27]), Err(PacketError::TooShort(27))));
    assert!(matches!(
        Packet::parse(&pkt[..MAX_PACKET_SIZE + 1]),
        Err(PacketError::TooLarge(_))
    ));

    let frames = [[0.0f32; 8]; 10];
    let len = encode_pcm_packet(name, 48_000, 2, DataType::Int16, 1, &frames, &mut pkt).unwrap();
    assert!(Packet::parse(&pkt[..len - 1]).is_err());

    // Wrong magic.
    pkt[0] = b'X';
    assert_eq!(Packet::parse(&pkt[..len]), Err(PacketError::BadMagic));
    pkt[0] = b'V';

    // Reserved bit 3 set in format_bit.
    pkt[7] |= 0x08;
    assert!(matches!(
        Packet::parse(&pkt[..len]),
        Err(PacketError::UnsupportedFormat(_))
    ));
}

/// Fuzzes `Packet::parse` and `decode_pcm_into` with random byte slices, header-prefixed random
/// payloads, truncated packets, and single-byte / bit-flip mutations of valid packets across all
/// four VBAN sub-protocols.
#[test]
fn fuzz_parser_and_decoder_never_panic() {
    let mut rng = Rng(0x5642_414E_2026_1230);
    let mut buf = [0u8; MAX_PACKET_SIZE + 64];
    let mut decoded = [[0.0f32; 8]; 256];

    // 1. Completely arbitrary byte slices of lengths 0..=MAX_PACKET_SIZE + 64.
    for i in 0..25_000 {
        let len = if i < buf.len() { i } else { rng.next_usize(buf.len()) };
        rng.fill(&mut buf[..len]);
        exercise_wire_bytes(&buf[..len], &mut decoded);
    }

    // 2. Arbitrary bytes that start with valid "VBAN" magic and various sub-protocols.
    for i in 0..25_000 {
        let len = 28 + rng.next_usize(MAX_PACKET_SIZE - 28 + 32);
        rng.fill(&mut buf[..len]);
        buf[0..4].copy_from_slice(b"VBAN");
        if i % 2 == 0 {
            // Bias toward valid sub-protocol bits to exercise deeper validation paths.
            let proto = ((i / 2) % 4) as u8 * 0x20;
            buf[4] = proto | (buf[4] & 0x1F);
        }
        exercise_wire_bytes(&buf[..len], &mut decoded);
    }

    // 3. Single-byte and bit-flip mutations of valid Audio, Serial, Text, and Service packets.
    let name = StreamName::new("FuzzStream").unwrap();
    let audio_frames = [[0.5f32; 8]; 16];
    let mut seeds: Vec<Vec<u8>> = Vec::new();

    for (dtype, ch) in [(DataType::Int16, 2), (DataType::Int24, 6), (DataType::Float32, 8)] {
        let mut out = [0u8; MAX_PACKET_SIZE];
        let n = encode_pcm_packet(name, 48_000, ch, dtype, 123, &audio_frames, &mut out).unwrap();
        seeds.push(out[..n].to_vec());
    }
    {
        let mut out = [0u8; MAX_PACKET_SIZE];
        let n = encode_serial_packet(name, 31_250, SerialKind::Midi, 1, 2, &[0x90, 64, 127], &mut out).unwrap();
        seeds.push(out[..n].to_vec());
        let n = encode_text_packet(name, 115_200, TextEncoding::Utf8, 0, 3, "Bus[0].Gain=-3;", &mut out).unwrap();
        seeds.push(out[..n].to_vec());
        let n = encode_service_packet(name, ServiceKind::Identification, 0, 0, 4, b"Echoline", &mut out).unwrap();
        seeds.push(out[..n].to_vec());
    }

    for seed in &seeds {
        // Every truncation.
        for cut in 0..=seed.len() {
            exercise_wire_bytes(&seed[..cut], &mut decoded);
        }
        // 2,000 random multi-bit mutations per seed.
        for _ in 0..2_000 {
            let mut mutated = seed.clone();
            let flips = 1 + rng.next_usize(4);
            for _ in 0..flips {
                let idx = rng.next_usize(mutated.len());
                mutated[idx] ^= 1u8.wrapping_shl(rng.next_usize(8) as u32);
            }
            exercise_wire_bytes(&mutated, &mut decoded);
        }
    }
}

fn exercise_wire_bytes(bytes: &[u8], decoded: &mut [Frame; 256]) {
    if let Ok(pkt) = Packet::parse(bytes) {
        match pkt {
            Packet::Audio(a) => {
                assert!(a.samples >= 1 && a.samples <= 256);
                assert!(a.channels >= 1 && a.channels <= 256);
                assert!(a.payload.len() <= MAX_DATA_SIZE);
                if let Ok(n) = decode_pcm_into(&a, decoded) {
                    assert_eq!(n, a.samples);
                    assert!(decoded[..n].iter().flatten().all(|x| x.is_finite()));
                }
            }
            Packet::Serial(s) => {
                assert!(s.payload.len() <= MAX_DATA_SIZE);
            }
            Packet::Text(t) => {
                assert!(t.text.len() <= MAX_DATA_SIZE);
                if t.encoding == TextEncoding::Ascii {
                    assert!(t.text.is_ascii());
                }
            }
            Packet::Service(svc) => {
                assert!(svc.payload.len() <= MAX_DATA_SIZE);
            }
        }
    }
}
