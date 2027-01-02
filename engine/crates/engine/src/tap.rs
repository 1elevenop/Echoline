//! The recorder's buffer between the audio thread and the disk thread.
//!
//! All tracks go in together or not at all, so they stay aligned whatever happens.

use crate::config::FIRST_BUS;
use echoline_dsp::{CHANNELS, Frame};
use echoline_mixer::{BUSES, Taps};
use rtrb::{Consumer, Producer, RingBuffer, chunks::ChunkError};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

/// Shortest block that the block queue is made for. Shorter ones only fill it earlier.
const SHORT_BLOCK: usize = 32;

/// One piece of audio for all tracks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub frames: usize,
    /// The mix's sample rate can change while recording, when A1's device goes away.
    pub rate: u32,
    /// Frames that did not fit in the buffer before this block.
    pub lost_before: u64,
}

#[derive(Default)]
pub struct TapControl {
    pub paused: AtomicBool,
    /// All frames that did not fit since the start.
    pub lost: AtomicU64,
}

/// The audio thread's end.
pub struct Tap {
    /// Slots: 0-7 are strips, 8-15 are buses.
    sources: Vec<usize>,
    channels: usize,
    samples: Producer<f32>,
    blocks: Producer<Block>,
    lost: u64,
    control: Arc<TapControl>,
}

/// The disk thread's end.
pub struct TapReader {
    tracks: usize,
    channels: usize,
    samples: Consumer<f32>,
    blocks: Consumer<Block>,
    pub control: Arc<TapControl>,
}

/// Makes a buffer of `frames` for these slots. Only the first `channels` of each are kept.
pub fn tap(sources: Vec<usize>, channels: usize, frames: usize) -> (Tap, TapReader) {
    assert!((1..=CHANNELS).contains(&channels));
    let tracks = sources.len();
    let (mut samples, mut samples_out) = RingBuffer::new(frames * tracks * channels);
    // Uses all the memory once. Otherwise Windows would hand it out on the audio thread.
    if let Ok(all) = samples.write_chunk(samples.slots()) {
        all.commit_all();
    }
    if let Ok(all) = samples_out.read_chunk(samples_out.slots()) {
        all.commit_all();
    }
    let (blocks, blocks_out) = RingBuffer::new(frames.div_ceil(SHORT_BLOCK));
    let control = Arc::new(TapControl::default());
    (
        Tap {
            sources,
            channels,
            samples,
            blocks,
            lost: 0,
            control: control.clone(),
        },
        TapReader {
            tracks,
            channels,
            samples: samples_out,
            blocks: blocks_out,
            control,
        },
    )
}

impl Tap {
    /// Adds the first `frames` of the taps and buses. Never allocates or waits.
    pub fn push(&mut self, taps: &Taps, buses: &[Vec<Frame>], frames: usize, rate: u32) {
        if self.control.paused.load(Relaxed) {
            return;
        }
        let need = frames * self.sources.len() * self.channels;
        let chunk: Result<_, ChunkError> = if self.blocks.slots() == 0 {
            Err(ChunkError::TooFewSlots(0))
        } else {
            self.samples.write_chunk_uninit(need)
        };
        let Ok(chunk) = chunk else {
            self.lost += frames as u64;
            self.control.lost.fetch_add(frames as u64, Relaxed);
            return;
        };
        let channels = self.channels;
        let source = |&slot: &usize| match slot {
            FIRST_BUS => &taps.a1[..frames],
            s if s < FIRST_BUS => &taps.strips[s][..frames],
            s => &buses[s - FIRST_BUS][..frames],
        };
        chunk.fill_from_iter(
            self.sources
                .iter()
                .flat_map(source)
                .flat_map(|f| f[..channels].iter().copied()),
        );
        let _ = self.blocks.push(Block {
            frames,
            rate,
            lost_before: std::mem::take(&mut self.lost),
        });
    }
}

impl TapReader {
    /// Adds the next block to `tracks` (one per source). `None`: nothing is waiting.
    pub fn next(&mut self, tracks: &mut [Vec<Frame>]) -> Option<Block> {
        assert_eq!(tracks.len(), self.tracks);
        let block = self.blocks.pop().ok()?;
        for t in tracks {
            let part = self
                .samples
                .read_chunk(block.frames * self.channels)
                .expect("the samples come before their block");
            let mut x = part.into_iter();
            t.extend((0..block.frames).map(|_| {
                let mut f = [0.0; CHANNELS];
                f[..self.channels].fill_with(|| x.next().unwrap_or(0.0));
                f
            }));
        }
        Some(block)
    }

    pub fn tracks(&self) -> usize {
        self.tracks
    }

    /// The audio thread's end is gone, so nothing new will come.
    pub fn ended(&self) -> bool {
        self.blocks.is_abandoned()
    }
}

const _: () = assert!(FIRST_BUS + BUSES == crate::config::SLOTS);

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_testkit::noise;

    /// Every source gets its own noise.
    fn sound(frames: usize) -> (Taps, Vec<Vec<Frame>>) {
        let make = |seed| -> Vec<Frame> { noise(seed, 0.5, frames * CHANNELS).as_chunks::<CHANNELS>().0.to_vec() };
        let mut t = Taps::new(frames);
        t.strips = (1..9).map(make).collect();
        t.a1 = make(20);
        (t, (30..38).map(make).collect())
    }

    #[test]
    fn every_source_arrives_exactly() {
        let (taps, buses) = sound(100);
        let (mut w, mut r) = tap(vec![0, 7, 8, 9, 15], 8, 1000);
        w.push(&taps, &buses, 100, 48000);
        w.push(&taps, &buses, 40, 44100);
        let mut got = vec![vec![]; 5];
        let block = |frames, rate| Block {
            frames,
            rate,
            lost_before: 0,
        };
        assert_eq!(r.next(&mut got), Some(block(100, 48000)));
        assert_eq!(r.next(&mut got), Some(block(40, 44100)));
        assert_eq!(r.next(&mut got), None);
        for (got, want) in got
            .iter()
            .zip([&taps.strips[0], &taps.strips[7], &taps.a1, &buses[1], &buses[7]])
        {
            assert_eq!(got[..100], want[..]);
            assert_eq!(got[100..], want[..40]);
        }
        assert!(!r.ended());
        drop(w);
        assert!(r.ended());
    }

    #[test]
    fn a_full_buffer_loses_all_tracks_together_and_counts() {
        let (taps, buses) = sound(100);
        let (mut w, mut r) = tap(vec![1, 9], 2, 250);
        for _ in 0..5 {
            w.push(&taps, &buses, 100, 48000);
        }
        let mut got = vec![vec![]; 2];
        assert_eq!(r.next(&mut got).unwrap().lost_before, 0);
        assert_eq!(r.next(&mut got).unwrap().lost_before, 0);
        assert_eq!(r.next(&mut got), None);
        assert_eq!(r.control.lost.load(Relaxed), 300);
        w.push(&taps, &buses, 100, 48000);
        assert_eq!(r.next(&mut got).unwrap().lost_before, 300);
        assert!(got.iter().all(|t| t.len() == 300));
        assert_eq!(got[1][250][..2], buses[1][50][..2]);
        assert_eq!(got[1][250][2..], [0.0; 6]);
    }

    #[test]
    fn many_short_blocks_do_not_break_it() {
        let (taps, buses) = sound(1);
        let (mut w, mut r) = tap(vec![0], 1, 320);
        for _ in 0..320 {
            w.push(&taps, &buses, 1, 48000);
        }
        let mut got = vec![vec![]];
        while r.next(&mut got).is_some() {}
        assert_eq!(got[0].len() as u64 + r.control.lost.load(Relaxed), 320);
    }

    #[test]
    fn a_pause_takes_nothing() {
        let (taps, buses) = sound(10);
        let (mut w, mut r) = tap(vec![0], 2, 100);
        r.control.paused.store(true, Relaxed);
        w.push(&taps, &buses, 10, 48000);
        assert_eq!(r.next(&mut [vec![]]), None);
        r.control.paused.store(false, Relaxed);
        w.push(&taps, &buses, 10, 48000);
        assert_eq!(r.next(&mut [vec![]]).unwrap().lost_before, 0);
    }
}
