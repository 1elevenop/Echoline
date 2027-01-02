//! Writes MP3 files through Windows Media Foundation.
//!
//! Runs on the disk thread only; [`Mp3Writer`] uses single-thread COM + Media Foundation.

#[cfg(windows)]
mod win {
    use echoline_dsp::Frame;
    use std::io;
    use std::path::Path;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::core::{HSTRING, Result};

    const STEREO_KBPS: &[u32] = &[96, 112, 128, 160, 192, 224, 256, 320];
    const MONO_KBPS: &[u32] = &[48, 56, 64, 80, 96, 112, 128];

    pub fn snap_kbps(channels: usize, wanted: u32) -> u32 {
        let list = if channels == 1 { MONO_KBPS } else { STEREO_KBPS };
        *list.iter().min_by_key(|&&k| k.abs_diff(wanted)).unwrap()
    }

    pub(crate) struct Mf {
        uninit_com: bool,
        started: bool,
    }

    impl Mf {
        pub(crate) fn enter() -> io::Result<Self> {
            // SAFETY: balanced by CoUninitialize in Drop when S_OK or S_FALSE was returned.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let uninit_com = if hr == RPC_E_CHANGED_MODE {
                false
            } else {
                hr.ok().map_err(io::Error::other)?;
                true
            };
            // SAFETY: balanced by MFShutdown in Drop.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }.map_err(io::Error::other)?;
            Ok(Self {
                uninit_com,
                started: true,
            })
        }
    }

    impl Drop for Mf {
        fn drop(&mut self) {
            if self.started {
                // SAFETY: MFStartup succeeded in `enter`.
                let _ = unsafe { MFShutdown() };
            }
            if self.uninit_com {
                // SAFETY: CoInitializeEx succeeded on this thread in `enter`.
                unsafe { CoUninitialize() };
            }
        }
    }

    pub struct Mp3Writer {
        writer: IMFSinkWriter,
        stream: u32,
        rate: u32,
        channels: usize,
        frames: u64,
        _mf: Mf,
    }

    impl Mp3Writer {
        pub fn new(path: &Path, rate: u32, channels: usize, kbps: u32) -> io::Result<Self> {
            if !(1..=2).contains(&channels) || ![44100, 48000].contains(&rate) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "MP3 supports 1 or 2 channels at 44100 or 48000 Hz",
                ));
            }
            let mf = Mf::enter()?;
            let (writer, stream) = init_writer(path, rate, channels, snap_kbps(channels, kbps))
                .map_err(|e| io::Error::other(format!("Media Foundation MP3 setup failed: {}", e.message())))?;
            Ok(Self {
                writer,
                stream,
                rate,
                channels,
                frames: 0,
                _mf: mf,
            })
        }

        pub fn frames(&self) -> u64 {
            self.frames
        }

        pub fn write(&mut self, block: &[Frame]) -> io::Result<()> {
            if block.is_empty() {
                return Ok(());
            }
            let bytes = block.len() * self.channels * size_of::<f32>();
            let t0 = self.frames * 10_000_000 / u64::from(self.rate);
            let t1 = (self.frames + block.len() as u64) * 10_000_000 / u64::from(self.rate);
            write_sample(&self.writer, self.stream, block, self.channels, bytes, t0, t1 - t0)
                .map_err(|e| io::Error::other(format!("MP3 write failed: {}", e.message())))?;
            self.frames += block.len() as u64;
            Ok(())
        }

        pub fn finish(self) -> io::Result<()> {
            // SAFETY: BeginWriting succeeded in `new`, and no further samples are written.
            unsafe { self.writer.Finalize() }
                .map_err(|e| io::Error::other(format!("MP3 finalize failed: {}", e.message())))
        }
    }

    fn init_writer(path: &Path, rate: u32, channels: usize, kbps: u32) -> Result<(IMFSinkWriter, u32)> {
        let url = HSTRING::from(path.as_os_str());
        // SAFETY: `url` is valid for the duration of the call and MFStartup has succeeded.
        let writer = unsafe { MFCreateSinkWriterFromURL(&url, None, None)? };

        let out_t = unsafe { MFCreateMediaType()? };
        unsafe {
            out_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_MP3)?;
            out_t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
            out_t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels as u32)?;
            out_t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, kbps * 1000 / 8)?;
        }
        let stream = unsafe { writer.AddStream(&out_t)? };

        let align = channels as u32 * 4;
        let in_t = unsafe { MFCreateMediaType()? };
        unsafe {
            in_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            in_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            in_t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
            in_t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels as u32)?;
            in_t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
            in_t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, align)?;
            in_t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * align)?;
            writer.SetInputMediaType(stream, &in_t, None)?;
            writer.BeginWriting()?;
        }
        Ok((writer, stream))
    }

    fn write_sample(
        writer: &IMFSinkWriter,
        stream: u32,
        block: &[Frame],
        channels: usize,
        bytes: usize,
        time: u64,
        duration: u64,
    ) -> Result<()> {
        // SAFETY: buffer is locked, filled with `bytes` bytes, unlocked, then committed via SetCurrentLength.
        unsafe {
            let buf = MFCreateMemoryBuffer(bytes as u32)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            let out = std::slice::from_raw_parts_mut(ptr.cast::<f32>(), block.len() * channels);
            for (dst, src) in out.chunks_exact_mut(channels).zip(block) {
                dst.copy_from_slice(&src[..channels]);
            }
            buf.Unlock()?;
            buf.SetCurrentLength(bytes as u32)?;

            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(time as i64)?;
            sample.SetSampleDuration(duration as i64)?;
            writer.WriteSample(stream, &sample)
        }
    }
}

#[cfg(not(windows))]
mod stub {
    use echoline_dsp::Frame;
    use std::io;
    use std::path::Path;

    pub fn snap_kbps(channels: usize, wanted: u32) -> u32 {
        let list: &[u32] = if channels == 1 {
            &[48, 56, 64, 80, 96, 112, 128]
        } else {
            &[96, 112, 128, 160, 192, 224, 256, 320]
        };
        *list.iter().min_by_key(|&&k| k.abs_diff(wanted)).unwrap()
    }

    pub struct Mp3Writer {
        frames: u64,
    }

    impl Mp3Writer {
        pub fn new(_path: &Path, _rate: u32, _channels: usize, _kbps: u32) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "MP3 recording runs only on Windows",
            ))
        }

        pub fn frames(&self) -> u64 {
            self.frames
        }

        pub fn write(&mut self, block: &[Frame]) -> io::Result<()> {
            self.frames += block.len() as u64;
            Ok(())
        }

        pub fn finish(self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
pub use stub::{Mp3Writer, snap_kbps};
#[cfg(windows)]
pub(crate) use win::Mf;
#[cfg(windows)]
pub use win::{Mp3Writer, snap_kbps};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrates_snap_to_supported_mp3_values() {
        assert_eq!(snap_kbps(2, 192), 192);
        assert_eq!(snap_kbps(2, 32), 96);
        assert_eq!(snap_kbps(1, 192), 128);
        assert_eq!(snap_kbps(1, 32), 48);
    }

    #[cfg(windows)]
    #[test]
    fn writes_mono_and_stereo_mp3_files() {
        use echoline_testkit::{on_channels, sine};

        let dir = std::env::temp_dir().join(format!("echoline-mp3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        for (rate, ch, kbps) in [(48000, 2, 192), (44100, 1, 192), (48000, 2, 32)] {
            let path = dir.join(format!("{rate}-{ch}-{kbps}.mp3"));
            std::fs::write(&path, []).unwrap();
            let mut w = Mp3Writer::new(&path, rate, ch, kbps).unwrap();
            let x = on_channels(&sine(1000.0, 0.25, rate.into(), rate as usize), &[0, 1]);
            for part in x.chunks(480) {
                w.write(part).unwrap();
            }
            assert_eq!(w.frames(), u64::from(rate));
            w.finish().unwrap();
            let b = std::fs::read(&path).unwrap();
            assert!(b.len() > 2000, "empty MP3: {}", b.len());
            assert!(
                b.starts_with(b"ID3") || (b[0] == 0xFF && (b[1] & 0xE0) == 0xE0),
                "unexpected header: {:?}",
                &b[..4]
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
