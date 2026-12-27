//! What the clock thread runs: device inputs → mixer → device outputs and the recorder.

use crate::tap::Tap;
use echoline_dsp::{CHANNELS, Frame};
use echoline_io::format::{ChannelIn, ChannelOut, read_channel, write_channel};
use echoline_io::link::{LinkReader, LinkWriter};
use echoline_mixer::{BUSES, HARDWARE_STRIPS, Mixer, STRIPS, Taps};
use rtrb::{Consumer, Producer, RingBuffer};

/// Longest piece mixed at once.
const PIECE: usize = 512;

/// A place in the graph that takes a link while the audio runs. Memory must not be freed on the
/// audio thread, so the old link goes back to the thread that sent the new one.
struct Slot<T> {
    now: Option<Box<T>>,
    new: Consumer<Option<Box<T>>>,
    old: Producer<Box<T>>,
}

/// The other end of a [`Slot`].
pub struct SlotEnd<T> {
    new: Producer<Option<Box<T>>>,
    old: Consumer<Box<T>>,
}

fn slot<T>() -> (Slot<T>, SlotEnd<T>) {
    let (new_in, new_out) = RingBuffer::new(16);
    let (old_in, old_out) = RingBuffer::new(16);
    (
        Slot {
            now: None,
            new: new_out,
            old: old_in,
        },
        SlotEnd {
            new: new_in,
            old: old_out,
        },
    )
}

impl<T> Slot<T> {
    fn update(&mut self) {
        // Without room for the old link, the change waits.
        while self.old.slots() > 0 {
            let Ok(new) = self.new.pop() else { return };
            if let Some(old) = std::mem::replace(&mut self.now, new) {
                let _ = self.old.push(old);
            }
        }
    }
}

impl<T> SlotEnd<T> {
    /// Puts a link into the graph, or takes the present one out. False when the graph does not run.
    pub fn send(&mut self, link: Option<T>) -> bool {
        self.collect();
        self.new.push(link.map(Box::new)).is_ok()
    }

    /// Frees what came back from the audio thread.
    pub fn collect(&mut self) {
        while self.old.pop().is_ok() {}
    }
}

pub struct Graph {
    pub mixer: Mixer,
    inputs: [Slot<LinkReader>; STRIPS],
    /// Buses A2-A5 and B1-B3. A1 (index 0) is the clock's own output.
    outputs: [Slot<LinkWriter>; BUSES],
    recorder: Slot<Tap>,
    from: Vec<Vec<Frame>>,
    to: Vec<Vec<Frame>>,
    scratch: Vec<f32>,
    taps: Taps,
}

pub struct GraphEnds {
    pub inputs: Vec<SlotEnd<LinkReader>>,
    pub outputs: Vec<SlotEnd<LinkWriter>>,
}

impl Graph {
    pub fn new(mixer: Mixer) -> (Self, GraphEnds, SlotEnd<Tap>) {
        let (recorder, recorder_end) = slot();
        let mut ends = GraphEnds {
            inputs: vec![],
            outputs: vec![],
        };
        let inputs = std::array::from_fn(|_| {
            let (s, e) = slot();
            ends.inputs.push(e);
            s
        });
        let outputs = std::array::from_fn(|_| {
            let (s, e) = slot();
            ends.outputs.push(e);
            s
        });
        let silent = || vec![vec![[0.0; CHANNELS]; PIECE]; STRIPS];
        (
            Self {
                mixer,
                inputs,
                outputs,
                recorder,
                from: silent(),
                to: silent(),
                scratch: vec![0.0; PIECE],
                taps: Taps::new(PIECE),
            },
            ends,
            recorder_end,
        )
    }

    fn update_slots(&mut self) {
        self.inputs.iter_mut().for_each(Slot::update);
        self.outputs.iter_mut().for_each(Slot::update);
        self.recorder.update();
    }

    /// Mixes `n <= PIECE` frames once `self.from[..][..n]` is filled, feeds the recorder tap,
    /// advances `time`, and sends to any connected link outputs.
    fn mix_and_send(&mut self, n: usize, time: &mut f64, rate: f64) {
        let input: [&[Frame]; STRIPS] = std::array::from_fn(|i| &self.from[i][..n]);
        let mut it = self.to.iter_mut();
        let mut output: [&mut [Frame]; BUSES] =
            std::array::from_fn(|_| &mut it.next().expect("one buffer per bus")[..n]);
        let taps = self.recorder.now.is_some().then_some(&mut self.taps);
        self.mixer.process_tapped(&input, &mut output, taps);
        if let Some(tap) = &mut self.recorder.now {
            tap.push(&self.taps, &self.to, n, rate as u32);
        }
        *time += n as f64 / rate;
        for (slot, x) in self.outputs.iter_mut().zip(&self.to) {
            if let Some(link) = &mut slot.now {
                link.write(&x[..n], *time);
            }
        }
    }

    /// Mixes one block for A1. `time` is "now" on the clock's device. Never allocates or waits.
    pub fn process(&mut self, a1: &mut [Frame], mut time: f64, rate: f64) {
        self.update_slots();
        for part in a1.chunks_mut(PIECE) {
            let n = part.len();
            for (slot, x) in self.inputs.iter_mut().zip(&mut self.from) {
                match &mut slot.now {
                    Some(link) => link.read(&mut x[..n], time),
                    None => x[..n].fill([0.0; CHANNELS]),
                }
            }
            self.mix_and_send(n, &mut time, rate);
            part.copy_from_slice(&self.to[0][..n]);
        }
    }

    /// Mixes one block for a device whose channels live in separate buffers (ASIO). Hardware
    /// strips without a link take stereo pairs from `inputs`; A1 writes into the first
    /// channels of `outputs`, and any channel beyond A1's 8 is cleared. Never allocates or waits.
    pub fn process_channels(
        &mut self,
        inputs: &[ChannelIn<'_>],
        outputs: &mut [ChannelOut<'_>],
        frames: usize,
        mut time: f64,
        rate: f64,
    ) {
        assert!(inputs.iter().all(|c| c.bytes.len() >= frames * c.sample.bytes()));
        assert!(outputs.iter().all(|c| c.bytes.len() >= frames * c.sample.bytes()));
        self.update_slots();
        let mut at = 0;
        while at < frames {
            let n = PIECE.min(frames - at);
            for (i, (slot, x)) in self.inputs.iter_mut().zip(&mut self.from).enumerate() {
                if let Some(link) = &mut slot.now {
                    link.read(&mut x[..n], time);
                } else {
                    x[..n].fill([0.0; CHANNELS]);
                    if i < HARDWARE_STRIPS {
                        for c in 0..2 {
                            if let Some(ch) = inputs.get(2 * i + c) {
                                let bps = ch.sample.bytes();
                                read_channel(ch.sample, &ch.bytes[at * bps..(at + n) * bps], &mut x[..n], c);
                            }
                        }
                    }
                }
            }
            self.mix_and_send(n, &mut time, rate);
            for (c, out) in outputs.iter_mut().enumerate() {
                let bps = out.sample.bytes();
                let dst = &mut out.bytes[at * bps..(at + n) * bps];
                if c < CHANNELS {
                    for (s, f) in self.scratch[..n].iter_mut().zip(&self.to[0][..n]) {
                        *s = f[c];
                    }
                    write_channel(out.sample, &self.scratch[..n], dst);
                } else {
                    dst.fill(0);
                }
            }
            at += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_io::link::link;
    use echoline_mixer::{State, create};
    use echoline_testkit::{CheckedAlloc, channel, no_alloc, on_channels, peak, sine, tone};

    #[global_allocator]
    static A: CheckedAlloc = CheckedAlloc;

    #[test]
    fn audio_goes_from_a_device_through_the_mixer_to_two_devices() {
        let rate = 48000.0;
        let (mut c, mixer) = create(State::default(), 48000.0);
        c.set_by_name("Strip[2].A3", 1.0).unwrap();
        c.set_by_name("Bus[2].Gain", -6.0).unwrap();
        let (mut g, mut ends, _recorder) = Graph::new(mixer);
        let (mut mic, r) = link(rate, rate, 600);
        let (w, mut phones) = link(rate, 44100.0, 900);
        assert!(ends.inputs[2].send(Some(r)));
        assert!(ends.outputs[2].send(Some(w)));
        let x = on_channels(&sine(1000.0, 0.25, rate, 96000), &[0, 1]);
        let (mut a1, mut a3) = (vec![], vec![]);
        for (k, block) in x.as_chunks::<480>().0.iter().enumerate() {
            let t = (k + 1) as f64 * 0.01;
            mic.write(block, t);
            let mut out = [[0.0; 8]; 480];
            no_alloc(|| g.process(&mut out, t, rate));
            a1.extend(out);
            let mut out = [[0.0; 8]; 441];
            phones.read(&mut out, t + 0.0101);
            a3.extend(out);
        }
        assert!((tone(&channel(&a1[48000..], 0), 1000.0, rate) - 0.25).abs() < 0.001);
        assert!((tone(&channel(&a3[44100..], 1), 1000.0, 44100.0) - 0.1253).abs() < 0.001);

        // Taking the device away gives silence, and the old link comes back to be freed here.
        assert!(ends.inputs[2].send(None));
        let mut out = [[0.0; 8]; 4800];
        no_alloc(|| g.process(&mut out, 9.0, rate));
        assert_eq!(peak(&channel(&out[..], 0)), 0.0);
        assert_eq!(ends.inputs[2].old.slots(), 1);
    }

    #[test]
    fn the_recorder_gets_what_plays() {
        let rate = 48000.0;
        let (mut c, mixer) = create(State::default(), 48000.0);
        c.set_by_name("Strip[0].A2", 1.0).unwrap();
        c.set_by_name("Bus[1].Gain", -6.0).unwrap();
        let (mut g, mut ends, mut recorder) = Graph::new(mixer);
        let (mut mic, r) = link(rate, rate, 1800);
        assert!(ends.inputs[0].send(Some(r)));
        let (tap, mut reader) = crate::tap::tap(vec![0, 8, 9], 2, 48000);
        assert!(recorder.send(Some(tap)));
        let x = on_channels(&sine(1000.0, 0.25, rate, 24000), &[0, 1]);
        let (mut a1, mut got) = (vec![], vec![vec![]; 3]);
        for (k, block) in x.as_chunks::<1200>().0.iter().enumerate() {
            let t = (k + 1) as f64 * 0.025;
            mic.write(block, t);
            let mut out = [[0.0; 8]; 1200];
            no_alloc(|| g.process(&mut out, t, rate));
            a1.extend(out);
        }
        while reader.next(&mut got).is_some() {}
        assert_eq!(got[1], a1);
        let level = |x: &[Frame]| tone(&channel(&x[12000..], 1), 1000.0, rate);
        assert!((level(&got[0]) - 0.25).abs() < 0.001);
        assert!((level(&got[2]) - 0.1253).abs() < 0.001);

        assert!(recorder.send(None));
        no_alloc(|| g.process(&mut [[0.0; 8]; 480], 9.0, rate));
        assert!(!reader.ended());
        recorder.collect();
        assert!(reader.ended());
    }

    #[test]
    fn direct_channels_are_sample_exact_without_allocating() {
        use echoline_io::format::{Sample, write_channel};
        use echoline_testkit::noise;

        let rate = 48000.0;
        let frames = 1200; // crosses PIECE = 512 three times
        let (_c, mixer) = create(State::default(), rate as f32);
        let (mut g, mut ends, _recorder) = Graph::new(mixer);

        let left = noise(1, 0.4, frames);
        let right = noise(2, 0.4, frames);
        let (mut in_l, mut in_r) = (vec![0u8; frames * 4], vec![0u8; frames * 4]);
        write_channel(Sample::Float32, &left, &mut in_l);
        write_channel(Sample::Float32, &right, &mut in_r);

        let mut out_bufs = vec![vec![0xAAu8; frames * 4]; 10];
        {
            let inputs = [
                ChannelIn {
                    sample: Sample::Float32,
                    bytes: &in_l,
                },
                ChannelIn {
                    sample: Sample::Float32,
                    bytes: &in_r,
                },
            ];
            let mut outputs: Vec<ChannelOut<'_>> = out_bufs
                .iter_mut()
                .map(|b| ChannelOut {
                    sample: Sample::Float32,
                    bytes: b,
                })
                .collect();
            no_alloc(|| g.process_channels(&inputs, &mut outputs, frames, 0.025, rate));
            no_alloc(|| g.process_channels(&inputs, &mut outputs, 0, 0.05, rate));
        }
        let read_f32 = |bytes: &[u8]| -> Vec<f32> {
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(f32::from_le_bytes)
                .collect()
        };
        // After the 5 ms startup ramp (240 frames), Strip[0] -> A1 is bit-exact.
        assert_eq!(read_f32(&out_bufs[0])[480..], left[480..]);
        assert_eq!(read_f32(&out_bufs[1])[480..], right[480..]);
        for ch in &out_bufs[2..8] {
            assert!(read_f32(ch).iter().all(|&v| v == 0.0));
        }
        for ch in &out_bufs[8..] {
            assert!(ch.iter().all(|&b| b == 0));
        }

        // A link attached to a hardware strip overrides its direct ASIO pair; removing it restores it.
        let (mut link_in, r) = link(rate, rate, 600);
        let silence = vec![[0.0; 8]; frames];
        link_in.write(&silence, 0.025);
        assert!(ends.inputs[0].send(Some(r)));
        {
            let inputs = [
                ChannelIn {
                    sample: Sample::Float32,
                    bytes: &in_l,
                },
                ChannelIn {
                    sample: Sample::Float32,
                    bytes: &in_r,
                },
            ];
            let mut outputs: Vec<ChannelOut<'_>> = out_bufs[..2]
                .iter_mut()
                .map(|b| ChannelOut {
                    sample: Sample::Float32,
                    bytes: b,
                })
                .collect();
            no_alloc(|| g.process_channels(&inputs, &mut outputs, frames, 0.05, rate));
        }
        assert!(read_f32(&out_bufs[0])[480..].iter().all(|&v| v == 0.0));
        assert!(ends.inputs[0].send(None));
        {
            let inputs = [
                ChannelIn {
                    sample: Sample::Float32,
                    bytes: &in_l,
                },
                ChannelIn {
                    sample: Sample::Float32,
                    bytes: &in_r,
                },
            ];
            let mut outputs: Vec<ChannelOut<'_>> = out_bufs[..2]
                .iter_mut()
                .map(|b| ChannelOut {
                    sample: Sample::Float32,
                    bytes: b,
                })
                .collect();
            no_alloc(|| g.process_channels(&inputs, &mut outputs, frames, 0.075, rate));
        }
        assert_eq!(read_f32(&out_bufs[0])[480..], left[480..]);
    }

    #[test]
    fn direct_channels_handle_mixed_formats_and_other_outputs() {
        use echoline_io::format::{Sample, write_channel};
        use echoline_testkit::{channel, sine, tone};

        let rate = 48000.0;
        let block = 600;
        let total = 48000;
        let (mut c, mixer) = create(State::default(), rate as f32);
        c.set_by_name("Strip[1].A1", 1.0).unwrap();
        c.set_by_name("Strip[1].A2", 1.0).unwrap();
        let (mut g, mut ends, _recorder) = Graph::new(mixer);
        let (w, mut a2) = link(rate, rate, 600);
        assert!(ends.outputs[1].send(Some(w)));

        let signal = sine(1000.0, 0.25, rate, total);
        let zeros = vec![0.0; block];
        let (mut in0, mut in1, mut in2) = (vec![0u8; block * 2], vec![0u8; block * 2], vec![0u8; block * 3]);
        write_channel(Sample::Int16, &zeros, &mut in0);
        write_channel(Sample::Int16, &zeros, &mut in1);
        let (mut out0, mut out1) = (vec![0u8; block * 4], vec![0u8; block * 8]);
        let (mut got_a1, mut got_a2) = (Vec::with_capacity(total), Vec::with_capacity(total));
        for (k, chunk) in signal.as_chunks::<600>().0.iter().enumerate() {
            write_channel(Sample::Int24, chunk, &mut in2);
            let inputs = [
                ChannelIn {
                    sample: Sample::Int16,
                    bytes: &in0,
                },
                ChannelIn {
                    sample: Sample::Int16,
                    bytes: &in1,
                },
                ChannelIn {
                    sample: Sample::Int24,
                    bytes: &in2,
                },
            ];
            let mut outputs = [
                ChannelOut {
                    sample: Sample::Int32,
                    bytes: &mut out0,
                },
                ChannelOut {
                    sample: Sample::Float64,
                    bytes: &mut out1,
                },
            ];
            let t = (k + 1) as f64 * (block as f64 / rate);
            no_alloc(|| g.process_channels(&inputs, &mut outputs, block, t, rate));
            let mut a1_frames = [[0.0; 8]; 600];
            read_channel(Sample::Int32, &out0, &mut a1_frames, 0);
            got_a1.extend_from_slice(&a1_frames);
            let mut a2_frames = [[0.0; 8]; 600];
            a2.read(&mut a2_frames, t + 0.0125);
            got_a2.extend_from_slice(&a2_frames);
        }

        // Strip[1] left (input channel 2, Int24) arrived on A1 left (Int32) and on A2 (link).
        assert!((tone(&channel(&got_a1[24000..], 0), 1000.0, rate) - 0.25).abs() < 0.001);
        assert!((tone(&channel(&got_a2[24000..], 0), 1000.0, rate) - 0.25).abs() < 0.001);
    }
}
