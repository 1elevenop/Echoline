//! Decodes compressed and container audio files through Windows Media Foundation.

#[cfg(windows)]
mod win {
    use crate::mp3::Mf;
    use echoline_dsp::{CHANNELS, Frame};
    use std::io;
    use std::mem::ManuallyDrop;
    use std::path::Path;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::{
        PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear, PropVariantToInt64,
    };
    use windows::Win32::System::Variant::VT_I8;
    use windows::core::{GUID, HSTRING, Result};

    pub struct MfDecoder {
        reader: IMFSourceReader,
        rate: u32,
        channels: usize,
        duration: f64,
        pending: Vec<Frame>,
        pending_at: usize,
        eof: bool,
        _mf: Mf,
    }

    impl MfDecoder {
        pub fn open(path: &Path) -> io::Result<Self> {
            let mf = Mf::enter()?;
            let (reader, rate, channels, duration) = open_reader(path)
                .map_err(|e| io::Error::other(format!("Cannot open {}: {}", path.display(), e.message())))?;
            if !(1..=CHANNELS).contains(&channels) || rate == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unsupported channel count or sample rate",
                ));
            }
            Ok(Self {
                reader,
                rate,
                channels,
                duration,
                pending: Vec::new(),
                pending_at: 0,
                eof: false,
                _mf: mf,
            })
        }

        pub fn rate(&self) -> u32 {
            self.rate
        }

        pub fn channels(&self) -> usize {
            self.channels
        }

        pub fn duration_seconds(&self) -> f64 {
            self.duration
        }

        pub fn seek_seconds(&mut self, seconds: f64) -> io::Result<()> {
            let pos = (seconds.clamp(0.0, self.duration.max(0.0)) * 10_000_000.0).round() as i64;
            let prop = PROPVARIANT {
                Anonymous: PROPVARIANT_0 {
                    Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                        vt: VT_I8,
                        Anonymous: PROPVARIANT_0_0_0 { hVal: pos },
                        ..Default::default()
                    }),
                },
            };
            // SAFETY: `GUID::zeroed()` is GUID_NULL (100-ns units) and `prop` is plain VT_I8.
            unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &prop) }
                .map_err(|e| io::Error::other(format!("Seek failed: {}", e.message())))?;
            self.pending.clear();
            self.pending_at = 0;
            self.eof = false;
            Ok(())
        }

        pub fn read(&mut self, out: &mut [Frame]) -> io::Result<usize> {
            while self.pending_at >= self.pending.len() && !self.eof {
                self.pending.clear();
                self.pending_at = 0;
                self.pull_sample()
                    .map_err(|e| io::Error::other(format!("Read failed: {}", e.message())))?;
            }
            let avail = self.pending.len() - self.pending_at;
            let n = out.len().min(avail);
            out[..n].copy_from_slice(&self.pending[self.pending_at..self.pending_at + n]);
            self.pending_at += n;
            Ok(n)
        }

        fn pull_sample(&mut self) -> Result<()> {
            let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            // SAFETY: pointers are valid stack locals; `sample` receives an owned COM reference.
            unsafe {
                self.reader
                    .ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            }
            if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(-2147467259)));
            }
            if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                let (rate, channels) = current_format(&self.reader)?;
                if (1..=CHANNELS).contains(&channels) && rate > 0 {
                    self.rate = rate;
                    self.channels = channels;
                }
            }
            if let Some(sample) = sample {
                // SAFETY: `ConvertToContiguousBuffer` returns a valid IMFMediaBuffer for this sample.
                unsafe {
                    let buf = sample.ConvertToContiguousBuffer()?;
                    let mut ptr = std::ptr::null_mut();
                    let mut len = 0u32;
                    buf.Lock(&mut ptr, None, Some(&mut len))?;
                    let floats = len as usize / size_of::<f32>();
                    let slice = std::slice::from_raw_parts(ptr.cast::<f32>(), floats);
                    for chs in slice.chunks_exact(self.channels) {
                        let mut f = [0.0; CHANNELS];
                        f[..self.channels].copy_from_slice(chs);
                        self.pending.push(f);
                    }
                    buf.Unlock()?;
                }
            }
            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                self.eof = true;
            }
            Ok(())
        }
    }

    fn current_format(reader: &IMFSourceReader) -> Result<(u32, usize)> {
        let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        // SAFETY: `reader` is valid and configured for audio.
        unsafe {
            let cur = reader.GetCurrentMediaType(stream)?;
            let rate = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let channels = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
            Ok((rate, channels))
        }
    }

    fn open_reader(path: &Path) -> Result<(IMFSourceReader, u32, usize, f64)> {
        let url = HSTRING::from(path.as_os_str());
        let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        // SAFETY: `url` lives through the call and `Mf::enter` succeeded.
        let reader = unsafe { MFCreateSourceReaderFromURL(&url, None)? };
        unsafe {
            let out_t = MFCreateMediaType()?;
            out_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            reader.SetCurrentMediaType(stream, None, &out_t)?;
        }
        let (rate, channels) = current_format(&reader)?;
        let duration = unsafe {
            match reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION) {
                Ok(mut prop) => {
                    let v = PropVariantToInt64(&prop).unwrap_or(0);
                    let _ = PropVariantClear(&mut prop);
                    v.max(0) as f64 / 10_000_000.0
                }
                Err(_) => 0.0,
            }
        };
        Ok((reader, rate, channels, duration))
    }
}

#[cfg(not(windows))]
mod stub {
    use echoline_dsp::Frame;
    use std::io;
    use std::path::Path;

    pub struct MfDecoder;

    impl MfDecoder {
        pub fn open(_path: &Path) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This file type opens only on Windows",
            ))
        }
        pub fn rate(&self) -> u32 {
            0
        }
        pub fn channels(&self) -> usize {
            0
        }
        pub fn duration_seconds(&self) -> f64 {
            0.0
        }
        pub fn seek_seconds(&mut self, _seconds: f64) -> io::Result<()> {
            Ok(())
        }
        pub fn read(&mut self, _out: &mut [Frame]) -> io::Result<usize> {
            Ok(0)
        }
    }
}

#[cfg(not(windows))]
pub use stub::MfDecoder;
#[cfg(windows)]
pub use win::MfDecoder;

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn decodes_mp3_and_seeks() {
        use super::MfDecoder;
        use crate::mp3::Mp3Writer;
        use echoline_testkit::{on_channels, sine};

        let dir = std::env::temp_dir().join(format!("echoline-mfdec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.mp3");
        std::fs::write(&path, []).unwrap();

        let mut w = Mp3Writer::new(&path, 48000, 2, 192).unwrap();
        let x = on_channels(&sine(1000.0, 0.25, 48000.0, 48000), &[0, 1]);
        w.write(&x).unwrap();
        w.finish().unwrap();

        let mut d = MfDecoder::open(&path).unwrap();
        assert_eq!((d.rate(), d.channels()), (48000, 2));
        assert!(d.duration_seconds() >= 0.9);
        let mut buf = vec![[0.0; 8]; 4800];
        assert!(d.read(&mut buf).unwrap() > 0);
        d.seek_seconds(0.5).unwrap();
        assert!(d.read(&mut buf).unwrap() > 0);

        drop(d);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
