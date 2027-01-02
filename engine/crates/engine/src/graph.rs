//! What the clock thread runs: device inputs → mixer → device outputs and the recorder.

use crate::player::PlayerReader;
use crate::tap::Tap;
use echoline_dsp::{CHANNELS, Frame};
use echoline_io::format::{ChannelIn, ChannelOut, read_channel, write_channel};
use echoline_io::link::{LinkReader, LinkWriter};
use echoline_mixer::{ASIO_BUSES, BUSES, HARDWARE_STRIPS, MAX_ASIO_CHANNELS, Mixer, STRIPS, Taps};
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

/// Number of VBAN incoming and outgoing streams.
pub const VBAN_STREAMS: usize = 8;

pub struct VbanInSlot {
    pub strip: usize,
    pub link: LinkReader,
}

pub struct VbanOutSlot {
    pub bus: usize,
    pub link: LinkWriter,
}

pub struct Graph {
    pub mixer: Mixer,
    inputs: [Slot<LinkReader>; STRIPS],
    /// Buses A2-A5 and B1-B3. A1 (index 0) is the clock's own output.
    outputs: [Slot<LinkWriter>; BUSES],
    vban_in: [Slot<VbanInSlot>; VBAN_STREAMS],
    vban_out: [Slot<VbanOutSlot>; VBAN_STREAMS],
    recorder: Slot<Tap>,
    player: Slot<PlayerReader>,
    from: Vec<Vec<Frame>>,
    to: Vec<Vec<Frame>>,
    vban_buf: Vec<Frame>,
    player_buf: Vec<Frame>,
    #[cfg(windows)]
    pub virtual_io: Option<crate::virtual_io::Virtual>,
    scratch: Vec<f32>,
    asio_out: Vec<Vec<f32>>,
    taps: Taps,
}

pub struct GraphEnds {
    pub inputs: Vec<SlotEnd<LinkReader>>,
    pub outputs: Vec<SlotEnd<LinkWriter>>,
    pub vban_in: Vec<SlotEnd<VbanInSlot>>,
    pub vban_out: Vec<SlotEnd<VbanOutSlot>>,
}

impl Graph {
    pub fn new(mixer: Mixer) -> (Self, GraphEnds, SlotEnd<Tap>, SlotEnd<PlayerReader>) {
        let (recorder, recorder_end) = slot();
        let (player, player_end) = slot();
        let mut ends = GraphEnds {
            inputs: vec![],
            outputs: vec![],
            vban_in: vec![],
            vban_out: vec![],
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
        let vban_in = std::array::from_fn(|_| {
            let (s, e) = slot();
            ends.vban_in.push(e);
            s
        });
        let vban_out = std::array::from_fn(|_| {
            let (s, e) = slot();
            ends.vban_out.push(e);
            s
        });
        let silent = || vec![vec![[0.0; CHANNELS]; PIECE]; STRIPS];
        (
            Self {
                mixer,
                inputs,
                outputs,
                vban_in,
                vban_out,
                recorder,
                player,
                from: silent(),
                to: silent(),
                vban_buf: vec![[0.0; CHANNELS]; PIECE],
                player_buf: vec![[0.0; CHANNELS]; PIECE],
                #[cfg(windows)]
                virtual_io: None,
                scratch: vec![0.0; PIECE],
                asio_out: vec![vec![0.0; PIECE]; MAX_ASIO_CHANNELS],
                taps: Taps::new(PIECE),
            },
            ends,
            recorder_end,
            player_end,
        )
    }

    fn update_slots(&mut self) {
        self.inputs.iter_mut().for_each(Slot::update);
        self.outputs.iter_mut().for_each(Slot::update);
        self.vban_in.iter_mut().for_each(Slot::update);
        self.vban_out.iter_mut().for_each(Slot::update);
        self.recorder.update();
        self.player.update();
    }

    /// Mixes `n <= PIECE` frames once `self.from[..][..n]` is filled, feeds the recorder tap,
    /// advances `time`, and sends to any connected link outputs.
    fn mix_and_send(&mut self, n: usize, time: &mut f64, rate: f64) {
        #[cfg(windows)]
        if let Some(v) = &mut self.virtual_io {
            v.receive(&mut self.from, n);
        }
        for slot in &mut self.vban_in {
            if let Some(vin) = &mut slot.now {
                vin.link.read(&mut self.vban_buf[..n], *time);
                let dst = &mut self.from[vin.strip][..n];
                for (d, s) in dst.iter_mut().zip(&self.vban_buf[..n]) {
                    for c in 0..CHANNELS {
                        d[c] += s[c];
                    }
                }
            }
        }
        let player = match &mut self.player.now {
            Some(p) => p.read(&mut self.player_buf[..n]).then_some(&self.player_buf[..n]),
            None => None,
        };
        let input: [&[Frame]; STRIPS] = std::array::from_fn(|i| &self.from[i][..n]);
        let mut it = self.to.iter_mut();
        let mut output: [&mut [Frame]; BUSES] =
            std::array::from_fn(|_| &mut it.next().expect("one buffer per bus")[..n]);
        let taps = self.recorder.now.is_some().then_some(&mut self.taps);
        self.mixer.process_with_player(&input, player, &mut output, taps);
        #[cfg(windows)]
        if let Some(v) = &mut self.virtual_io {
            v.send(&self.to, n);
        }
        if let Some(tap) = &mut self.recorder.now {
            tap.push(&self.taps, &self.to, n, rate as u32);
        }
        *time += n as f64 / rate;
        for slot in &mut self.vban_out {
            if let Some(vout) = &mut slot.now {
                vout.link.write(&self.to[vout.bus][..n], *time);
            }
        }
        for (slot, x) in self.outputs.iter_mut().zip(&self.to) {
            if let Some(link) = &mut slot.now {
                link.write(&x[..n], *time);
            }
        }
    }

    /// Mixes one block for A1. `time` is "now" on the clock's device. Never allocates or waits.
    pub fn process(&mut self, a1: &mut [Frame], mut time: f64, rate: f64) {
        self.update_slots();
        #[cfg(windows)]
        if let Some(v) = &mut self.virtual_io {
            v.begin(a1.len(), rate as u32);
        }
        #[cfg(windows)]
        let mut remaining = a1.len();
        for part in a1.chunks_mut(PIECE) {
            let n = part.len();
            #[cfg(windows)]
            let end_block = {
                remaining -= n;
                remaining == 0
            };
            for (slot, x) in self.inputs.iter_mut().zip(&mut self.from) {
                match &mut slot.now {
                    Some(link) => link.read(&mut x[..n], time),
                    None => x[..n].fill([0.0; CHANNELS]),
                }
            }
            self.mix_and_send(n, &mut time, rate);
            part.copy_from_slice(&self.to[0][..n]);
            #[cfg(windows)]
            if let Some(v) = &self.virtual_io
                && end_block
            {
                v.finish();
            }
        }
    }

    /// Mixes one block for a device whose channels live in separate buffers (ASIO). Hardware
    /// strips without a link take `Patch.asio[]` inputs, and A1-A5 write to `Patch.OutA1..A5[]`
    /// (up to 64 channels, summing buses that share a channel). Never allocates or waits.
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
        #[cfg(windows)]
        if let Some(v) = &mut self.virtual_io {
            v.begin(frames, rate as u32);
        }
        let out_count = outputs.len().min(MAX_ASIO_CHANNELS);
        let mut at = 0;
        while at < frames {
            let n = PIECE.min(frames - at).min(self.mixer.asio_patch_mut().incoming.len());
            self.mixer.sync_changes();
            let patch = self.mixer.asio_patch_mut();
            for (i, (slot, x)) in self.inputs.iter_mut().zip(&mut self.from).enumerate() {
                if let Some(link) = &mut slot.now {
                    link.read(&mut x[..n], time);
                } else {
                    x[..n].fill([0.0; CHANNELS]);
                    if i < HARDWARE_STRIPS {
                        for c in 0..2 {
                            patch.inputs[2 * i + c].drive(&mut self.scratch[..n], |ch, off, gain| {
                                let Some(src) = inputs.get(ch - 1) else { return };
                                let bps = src.sample.bytes();
                                let seg_len = gain.map_or(n, |g| g.len());
                                let bytes = &src.bytes[(at + off) * bps..(at + off + seg_len) * bps];
                                read_channel(src.sample, bytes, &mut x[off..off + seg_len], c);
                                if let Some(g) = gain {
                                    for (frame, &k) in x[off..off + seg_len].iter_mut().zip(g) {
                                        frame[c] *= k;
                                    }
                                }
                            });
                        }
                    }
                }
            }
            patch.external_frames = n;
            patch.incoming[..n].fill([0.0; CHANNELS]);
            for (c, route) in patch.fx_inputs.iter_mut().enumerate() {
                route.drive(&mut self.scratch[..n], |ch, off, gain| {
                    let Some(src) = inputs.get(ch - 1) else { return };
                    let bps = src.sample.bytes();
                    let length = gain.map_or(n, |g| g.len());
                    let bytes = &src.bytes[(at + off) * bps..(at + off + length) * bps];
                    let part = &mut patch.incoming[off..off + length];
                    read_channel(src.sample, bytes, part, c);
                    if let Some(g) = gain {
                        for (frame, &k) in part.iter_mut().zip(g) {
                            frame[c] *= k;
                        }
                    }
                });
            }
            self.mix_and_send(n, &mut time, rate);
            for buf in &mut self.asio_out[..out_count] {
                buf[..n].fill(0.0);
            }
            let patch = self.mixer.asio_patch_mut();
            for b in 0..ASIO_BUSES {
                let bus_frames = &self.to[b][..n];
                for c in 0..CHANNELS {
                    patch.outputs[b][c].drive(&mut self.scratch[..n], |ch, off, gain| {
                        let Some(dst) = self.asio_out[..out_count].get_mut(ch - 1) else {
                            return;
                        };
                        if let Some(g) = gain {
                            for k in 0..g.len() {
                                dst[off + k] += bus_frames[off + k][c] * g[k];
                            }
                        } else {
                            for k in 0..n {
                                dst[k] += bus_frames[k][c];
                            }
                        }
                    });
                }
            }
            for (c, route) in patch.fx_outputs.iter_mut().enumerate() {
                route.drive(&mut self.scratch[..n], |ch, off, gain| {
                    let Some(dst) = self.asio_out[..out_count].get_mut(ch - 1) else {
                        return;
                    };
                    let length = gain.map_or(n, |g| g.len());
                    for k in 0..length {
                        dst[off + k] += patch.outgoing[off + k][c] * gain.map_or(1.0, |g| g[k]);
                    }
                });
            }
            for (ch, out) in outputs.iter_mut().enumerate() {
                let bps = out.sample.bytes();
                let dst = &mut out.bytes[at * bps..(at + n) * bps];
                if ch < out_count {
                    write_channel(out.sample, &self.asio_out[ch][..n], dst);
                } else {
                    dst.fill(0);
                }
            }
            at += n;
            #[cfg(windows)]
            if let Some(v) = &self.virtual_io
                && at == frames
            {
                v.finish();
            }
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
        let (mut g, mut ends, _recorder, _player) = Graph::new(mixer);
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
        let (mut g, mut ends, mut recorder, _player) = Graph::new(mixer);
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
    fn the_player_plays_through_the_graph_without_allocating() {
        let rate = 48000.0;
        let (_c, mixer) = create(State::default(), 48000.0);
        let (mut g, _ends, _recorder, mut player) = Graph::new(mixer);
        let (mut prod, reader, eof) = crate::player::player_stream(48000);
        let control = reader.control.clone();
        assert!(player.send(Some(reader)));
        let x = on_channels(&sine(1000.0, 0.25, rate, 24000), &[0, 1]);
        for &f in &x {
            prod.push(f).unwrap();
        }
        eof.store(true, std::sync::atomic::Ordering::Release);
        control.playing.store(true, std::sync::atomic::Ordering::Release);

        let mut a1 = vec![];
        for _ in 0..50 {
            let mut out = [[0.0; 8]; 480];
            no_alloc(|| g.process(&mut out, 0.0, rate));
            a1.extend(out);
        }
        assert!((tone(&channel(&a1[4800..], 0), 1000.0, rate) - 0.25).abs() < 0.001);
        assert_eq!(control.played_frames.load(std::sync::atomic::Ordering::Relaxed), 24000);

        // Next process drains 0 frames and sees EOF.
        let mut out = [[0.0; 8]; 480];
        no_alloc(|| g.process(&mut out, 0.0, rate));
        assert!(control.eof_seen.load(std::sync::atomic::Ordering::Acquire));
        assert!(!control.playing.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn external_returns_use_their_own_channels_without_a_digital_feedback_path() {
        use echoline_io::format::Sample;
        let (mut controller, mixer) = create(State::default(), 48000.0);
        for (name, value) in [
            ("Strip[0].A1", 0.0),
            ("Strip[1].A1", 0.0),
            ("Strip[2].A1", 0.0),
            ("Strip[0].Fx1", 10.0),
            ("Strip[0].Fx2", 10.0),
            ("Strip[0].PostFx1", 0.0),
            ("Strip[0].Gain", -60.0),
            ("Bus[0].ReturnFx1", 10.0),
            ("Patch.FxSend[0]", 3.0),
            ("Patch.FxSend[1]", 4.0),
            ("Patch.FxSend[2]", 5.0),
            ("Patch.FxReturn[0]", 3.0),
            ("Patch.FxReturn[1]", 4.0),
            ("Patch.FxReturn[2]", 5.0),
            ("Patch.FxReturn[3]", 64.0),
        ] {
            controller.set_by_name(name, value).unwrap();
        }
        let (mut g, _ends, _rec, _player) = Graph::new(mixer);
        let samples = [0.25_f32, -0.125, 0.2, -0.3, 0.9];
        let n = 1213;
        let raw = samples.map(|x| x.to_le_bytes().repeat(n));
        let inputs = raw.each_ref().map(|bytes| ChannelIn {
            sample: Sample::Float32,
            bytes,
        });
        let mut data = vec![vec![0u8; n * 4]; 5];
        let mut outputs: Vec<_> = data
            .iter_mut()
            .map(|bytes| ChannelOut {
                sample: Sample::Float32,
                bytes,
            })
            .collect();
        no_alloc(|| g.process_channels(&inputs, &mut outputs, n, 0.025, 48000.0));
        for (buf, want) in data.iter().zip([0.2, -0.3, 0.25, -0.125, 0.0]) {
            for word in buf[4 * 650..].as_chunks::<4>().0 {
                let got = f32::from_le_bytes(*word);
                assert!((got - want).abs() < 0.0001, "{got} vs {want}");
            }
        }
        // Switching the clock back to shared mode cannot replay the last ASIO return.
        let mut silence = [[0.0; 8]; 256];
        no_alloc(|| g.process(&mut silence, 0.05, 48000.0));
        assert!(silence[220..].iter().flatten().all(|v| v.abs() < 1e-5));
    }

    #[test]
    fn direct_channels_are_sample_exact_without_allocating() {
        use echoline_io::format::{Sample, write_channel};
        use echoline_testkit::noise;

        let rate = 48000.0;
        let frames = 1200; // crosses PIECE = 512 three times
        let (_c, mixer) = create(State::default(), rate as f32);
        let (mut g, mut ends, _recorder, _player) = Graph::new(mixer);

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
        let (mut g, mut ends, _recorder, _player) = Graph::new(mixer);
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

    #[test]
    fn asio_patch_supports_64_channels_mixed_formats_bus_summing_and_fades() {
        use echoline_io::format::{Sample, write_channel};
        use echoline_testkit::{channel, max_step, sine, tone};

        let rate = 48000.0;
        let frames = 1200;
        let (mut c, mixer) = create(State::default(), rate as f32);
        // Strip[0] -> A1, Strip[1] -> A2 (not A1).
        c.set_by_name("Strip[1].A1", 0.0).unwrap();
        c.set_by_name("Strip[1].A2", 1.0).unwrap();
        // Patch 64th input channel to Strip[0] L, 63rd to Strip[1] L; both A1[0] and A2[0] -> output 64.
        c.set_by_name("Patch.asio[0]", 64.0).unwrap();
        c.set_by_name("Patch.asio[2]", 63.0).unwrap();
        c.set_by_name("Patch.OutA1[0]", 64.0).unwrap();
        c.set_by_name("Patch.OutA2[0]", 64.0).unwrap();
        c.set_by_name("Patch.OutA1[1]", 0.0).unwrap();
        let (mut g, _ends, _rec, _player) = Graph::new(mixer);

        let formats = [
            Sample::Float32,
            Sample::Int16,
            Sample::Int24,
            Sample::Int32,
            Sample::Float64,
            Sample::Int32Low(24),
        ];
        let mut in_bufs: Vec<(Sample, Vec<u8>)> = (0..64)
            .map(|ch| {
                let s = formats[ch % formats.len()];
                (s, vec![0u8; frames * s.bytes()])
            })
            .collect();
        let mut out_bufs: Vec<(Sample, Vec<u8>)> = (0..64)
            .map(|ch| {
                let s = formats[(ch + 2) % formats.len()];
                (s, vec![0u8; frames * s.bytes()])
            })
            .collect();

        let s64 = sine(1000.0, 0.25, rate, frames);
        let s63 = sine(2000.0, 0.2, rate, frames);
        write_channel(in_bufs[63].0, &s64, &mut in_bufs[63].1);
        write_channel(in_bufs[62].0, &s63, &mut in_bufs[62].1);

        {
            let inputs: Vec<ChannelIn<'_>> = in_bufs
                .iter()
                .map(|(sample, b)| ChannelIn {
                    sample: *sample,
                    bytes: b,
                })
                .collect();
            let mut outputs: Vec<ChannelOut<'_>> = out_bufs
                .iter_mut()
                .map(|(sample, b)| ChannelOut {
                    sample: *sample,
                    bytes: b,
                })
                .collect();
            no_alloc(|| g.process_channels(&inputs, &mut outputs, frames, 0.025, rate));
        }

        let mut got = [[0.0; 8]; 1200];
        read_channel(out_bufs[63].0, &out_bufs[63].1, &mut got, 0);
        // Channel 64 carries the sum of A1 (1 kHz @ 0.25) and A2 (2 kHz @ 0.2).
        assert!((tone(&channel(&got[480..], 0), 1000.0, rate) - 0.25).abs() < 0.002);
        assert!((tone(&channel(&got[480..], 0), 2000.0, rate) - 0.20).abs() < 0.002);
        // Output 2 was turned off (0).
        let mut got_off = [[0.0; 8]; 1200];
        read_channel(out_bufs[1].0, &out_bufs[1].1, &mut got_off, 0);
        assert!(got_off[480..].iter().all(|f| f[0] == 0.0));

        // Switching Patch.asio[0] and Patch.OutA1[0] mid-stream fades out and in without clicking.
        let s1 = sine(500.0, 0.25, rate, frames);
        write_channel(in_bufs[0].0, &s1, &mut in_bufs[0].1);
        c.set_by_name("Patch.asio[0]", 1.0).unwrap();
        let steady = channel(&got[480..], 0);
        let steady_step = max_step(&steady);
        let mut before_and_after = steady;
        {
            let inputs: Vec<ChannelIn<'_>> = in_bufs
                .iter()
                .map(|(sample, b)| ChannelIn {
                    sample: *sample,
                    bytes: b,
                })
                .collect();
            let mut outputs: Vec<ChannelOut<'_>> = out_bufs
                .iter_mut()
                .map(|(sample, b)| ChannelOut {
                    sample: *sample,
                    bytes: b,
                })
                .collect();
            no_alloc(|| g.process_channels(&inputs, &mut outputs, frames, 0.05, rate));
        }
        read_channel(out_bufs[63].0, &out_bufs[63].1, &mut got, 0);
        before_and_after.extend(channel(&got, 0));
        assert!(
            max_step(&before_and_after) <= steady_step + 0.002,
            "step {} vs steady {}",
            max_step(&before_and_after),
            steady_step
        );
        assert!((tone(&channel(&got[600..], 0), 500.0, rate) - 0.25).abs() < 0.002);
    }

    #[test]
    fn vban_slots_pass_audio_without_allocating() {
        let rate = 48000.0;
        let (mut c, mixer) = create(State::default(), 48000.0);
        c.set_by_name("Strip[0].A1", 0.0).unwrap();
        c.set_by_name("Strip[3].A1", 1.0).unwrap();
        c.set_by_name("Strip[0].A2", 1.0).unwrap();
        let (mut g, mut ends, _recorder, _player) = Graph::new(mixer);
        let (mut vban_tx_in, vban_rx_in) = link(rate, rate, 600);
        let (vban_tx_out, mut vban_rx_out) = link(rate, rate, 600);
        assert!(ends.vban_in[0].send(Some(VbanInSlot {
            strip: 3,
            link: vban_rx_in,
        })));
        assert!(ends.vban_out[0].send(Some(VbanOutSlot {
            bus: 1,
            link: vban_tx_out,
        })));
        let (mut strip0_w, strip0_r) = link(rate, rate, 600);
        assert!(ends.inputs[0].send(Some(strip0_r)));

        let x = on_channels(&sine(1000.0, 0.25, rate, 48000), &[0, 1]);
        let (mut a1, mut a2_vban) = (vec![], vec![]);
        for (k, block) in x.as_chunks::<480>().0.iter().enumerate() {
            let t = (k + 1) as f64 * 0.01;
            vban_tx_in.write(block, t);
            strip0_w.write(block, t);
            let mut out = [[0.0; 8]; 480];
            no_alloc(|| g.process(&mut out, t, rate));
            a1.extend(out);
            let mut vout = [[0.0; 8]; 480];
            vban_rx_out.read(&mut vout, t + 0.01);
            a2_vban.extend(vout);
        }
        assert!((tone(&channel(&a1[24000..], 0), 1000.0, rate) - 0.25).abs() < 0.002);
        assert!((tone(&channel(&a2_vban[24000..], 1), 1000.0, rate) - 0.25).abs() < 0.002);
    }

    fn f32_bytes(x: &[f32]) -> Vec<u8> {
        x.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn asio_clock_carries_external_fx_to_recorder_vban_and_player() {
        use crate::player::player_stream;
        use echoline_io::format::Sample;
        use echoline_testkit::{channel, no_alloc, on_channels, sine, tone};
        use std::sync::atomic::Ordering;

        let rate = 48000.0;
        let frames = 480;
        let blocks = 20;
        let total = frames * blocks;
        let (mut c, mixer) = create(State::default(), rate as f32);
        for (name, value) in [
            ("Strip[0].A1", 0.0),
            ("Strip[0].Gain", -60.0),
            ("Strip[0].PostFx1", 0.0),
            ("Strip[0].Fx1", 10.0),
            ("Strip[1].A1", 1.0),
            ("Strip[1].PostFx2", 1.0),
            ("Strip[1].Fx2", 10.0),
            ("Strip[2].A1", 1.0),
            ("Strip[3].A1", 0.0),
            ("Strip[4].A1", 0.0),
            ("Strip[5].A1", 0.0),
            ("Strip[6].A1", 0.0),
            ("Strip[7].A1", 0.0),
            ("Bus[0].ReturnFx1", 10.0),
            ("Bus[0].ReturnFx2", 0.0),
            ("Bus[5].ReturnFx1", 0.0),
            ("Bus[5].ReturnFx2", 10.0),
            ("Patch.FxSend[0]", 5.0),
            ("Patch.FxSend[1]", 6.0),
            ("Patch.FxSend[2]", 7.0),
            ("Patch.FxSend[3]", 8.0),
            ("Patch.FxReturn[0]", 11.0),
            ("Patch.FxReturn[1]", 12.0),
            ("Patch.FxReturn[2]", 13.0),
            ("Patch.FxReturn[3]", 14.0),
            ("Recorder.A1", 0.0),
            ("Recorder.B1", 1.0),
        ] {
            c.set_by_name(name, value).unwrap();
        }
        for ch in 2..8 {
            c.set_by_name(&format!("Patch.OutA1[{ch}]"), 0.0).unwrap();
        }

        // Stereo signals keep left and right apart: a swap would show in the frequencies.
        let s0l = sine(1000.0, 0.25, rate, total);
        let s0r = sine(1200.0, 0.20, rate, total);
        let s1l = sine(500.0, 0.20, rate, total);
        let s1r = sine(600.0, 0.15, rate, total);
        let fx1l = sine(2000.0, 0.12, rate, total);
        let fx1r = sine(2200.0, 0.08, rate, total);
        let fx2l = sine(3000.0, 0.06, rate, total);
        let fx2r = sine(3200.0, 0.04, rate, total);
        let zero = vec![0.0f32; total];
        let signals: [&[f32]; 14] = [
            &s0l, &s0r, &s1l, &s1r, &zero, &zero, &zero, &zero, &zero, &zero, &fx1l, &fx1r, &fx2l, &fx2r,
        ];
        let input_bytes: Vec<Vec<u8>> = signals.iter().map(|x| f32_bytes(x)).collect();
        let vbl = sine(4000.0, 0.10, rate, total);
        let vbr = sine(4200.0, 0.05, rate, total);
        let vban_in: Vec<Frame> = vbl
            .iter()
            .zip(&vbr)
            .map(|(&l, &r)| [l, r, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
            .collect();

        let (mut g, mut ends, mut recorder, mut player) = Graph::new(mixer);
        let (mut vban_tx_in, vban_rx_in) = link(rate, rate, 600);
        assert!(ends.vban_in[0].send(Some(VbanInSlot {
            strip: 2,
            link: vban_rx_in,
        })));
        let (vban_tx_a1, mut vban_rx_a1) = link(rate, rate, 600);
        let (vban_tx_b1, mut vban_rx_b1) = link(rate, rate, 600);
        assert!(ends.vban_out[0].send(Some(VbanOutSlot {
            bus: 0,
            link: vban_tx_a1,
        })));
        assert!(ends.vban_out[1].send(Some(VbanOutSlot {
            bus: 5,
            link: vban_tx_b1,
        })));
        let (mut prod, reader, eof) = player_stream(48000);
        let control = reader.control.clone();
        assert!(player.send(Some(reader)));
        let played = on_channels(&sine(1500.0, 0.10, rate, total), &[0, 1]);
        for f in &played {
            prod.push(*f).unwrap();
        }
        eof.store(true, Ordering::Release);
        control.playing.store(true, Ordering::Release);
        // Strips 0, 1, 2, A1 and B1: the strip taps are before the fader, the bus taps are finished.
        let (tap, mut tap_reader) = crate::tap::tap(vec![0, 1, 2, 8, 13], 2, total * 4);
        assert!(recorder.send(Some(tap)));

        let mut out_bufs = vec![vec![0u8; frames * 4]; 8];
        let mut asio_out: Vec<Vec<Frame>> = (0..8).map(|_| Vec::with_capacity(total)).collect();
        let mut vban_a1: Vec<Frame> = Vec::with_capacity(total);
        let mut vban_b1: Vec<Frame> = Vec::with_capacity(total);
        for k in 0..blocks {
            let start = k * frames;
            let end = start + frames;
            let t = (k + 1) as f64 * (frames as f64 / rate);
            vban_tx_in.write(&vban_in[start..end], t);
            let inputs: Vec<ChannelIn<'_>> = input_bytes
                .iter()
                .map(|b| ChannelIn {
                    sample: Sample::Float32,
                    bytes: &b[start * 4..end * 4],
                })
                .collect();
            {
                let mut outputs: Vec<ChannelOut<'_>> = out_bufs
                    .iter_mut()
                    .map(|b| ChannelOut {
                        sample: Sample::Float32,
                        bytes: &mut b[..],
                    })
                    .collect();
                no_alloc(|| g.process_channels(&inputs, &mut outputs, frames, t, rate));
            }
            for (ch, buf) in out_bufs.iter().enumerate() {
                let mut tmp = vec![[0.0f32; 8]; frames];
                read_channel(Sample::Float32, buf, &mut tmp, 0);
                asio_out[ch].extend_from_slice(&tmp[..frames]);
            }
            let mut va = vec![[0.0f32; 8]; frames];
            vban_rx_a1.read(&mut va, t + frames as f64 / rate);
            vban_a1.extend_from_slice(&va);
            let mut vb = vec![[0.0f32; 8]; frames];
            vban_rx_b1.read(&mut vb, t + frames as f64 / rate);
            vban_b1.extend_from_slice(&vb);
        }

        let start = 2400;
        let tone_at = |x: &[Frame], ch: usize, f: f64| tone(&channel(&x[start..], ch), f, rate);
        let near = |got: f64, want: f64, what: &str| {
            assert!((got - want).abs() < 0.02, "{what}: {got:.4}, expected {want:.4}");
        };
        // A1's ASIO output has strip 1 (dry), the FX1 return and the VBAN input.
        near(tone_at(&asio_out[0], 0, 500.0), 0.20, "A1 L strip 1");
        near(tone_at(&asio_out[0], 0, 2000.0), 0.12, "A1 L FX1 return");
        near(tone_at(&asio_out[0], 0, 4000.0), 0.10, "A1 L VBAN input");
        assert!(tone_at(&asio_out[0], 0, 3000.0) < 0.005, "FX2 leaked into A1");
        assert!(tone_at(&asio_out[0], 0, 1000.0) < 0.005, "strip 0 leaked into A1");
        near(tone_at(&asio_out[1], 0, 600.0), 0.15, "A1 R strip 1");
        near(tone_at(&asio_out[1], 0, 2200.0), 0.08, "A1 R FX1 return");
        near(tone_at(&asio_out[1], 0, 4200.0), 0.05, "A1 R VBAN input");
        assert!(tone_at(&asio_out[1], 0, 3200.0) < 0.005, "FX2 leaked into A1 R");
        assert!(asio_out[2].iter().flatten().all(|&v| v == 0.0));
        assert!(asio_out[3].iter().flatten().all(|&v| v == 0.0));
        // External sends leave on channels 5-8, each side alone, and no return feeds back into them.
        near(tone_at(&asio_out[4], 0, 1000.0), 0.25, "FX1 send L");
        assert!(tone_at(&asio_out[4], 0, 1200.0) < 0.005, "FX1 send L has R");
        assert!(tone_at(&asio_out[4], 0, 2000.0) < 0.005, "FX1 return fed back");
        near(tone_at(&asio_out[5], 0, 1200.0), 0.20, "FX1 send R");
        assert!(tone_at(&asio_out[5], 0, 1000.0) < 0.005, "FX1 send R has L");
        near(tone_at(&asio_out[6], 0, 500.0), 0.20, "FX2 send L");
        assert!(tone_at(&asio_out[6], 0, 600.0) < 0.005, "FX2 send L has R");
        assert!(tone_at(&asio_out[6], 0, 3000.0) < 0.005, "FX2 return fed back");
        near(tone_at(&asio_out[7], 0, 600.0), 0.15, "FX2 send R");
        assert!(tone_at(&asio_out[7], 0, 500.0) < 0.005, "FX2 send R has L");
        // VBAN out A1 and B1 carry the finished buses.
        near(tone_at(&vban_a1, 0, 500.0), 0.20, "VBAN A1 L strip 1");
        near(tone_at(&vban_a1, 0, 2000.0), 0.12, "VBAN A1 L FX1 return");
        near(tone_at(&vban_a1, 0, 4000.0), 0.10, "VBAN A1 L VBAN input");
        near(tone_at(&vban_a1, 1, 600.0), 0.15, "VBAN A1 R strip 1");
        near(tone_at(&vban_a1, 1, 2200.0), 0.08, "VBAN A1 R FX1 return");
        near(tone_at(&vban_a1, 1, 4200.0), 0.05, "VBAN A1 R VBAN input");
        assert!(tone_at(&vban_a1, 0, 3000.0) < 0.005, "FX2 leaked into VBAN A1");
        near(tone_at(&vban_b1, 0, 3000.0), 0.06, "VBAN B1 L FX2 return");
        near(tone_at(&vban_b1, 0, 1500.0), 0.10, "VBAN B1 L player");
        near(tone_at(&vban_b1, 1, 3200.0), 0.04, "VBAN B1 R FX2 return");
        near(tone_at(&vban_b1, 1, 1500.0), 0.10, "VBAN B1 R player");
        assert!(tone_at(&vban_b1, 0, 500.0) < 0.005, "strip 1 leaked into B1");

        let mut got = vec![vec![]; 5];
        while tap_reader.next(&mut got).is_some() {}
        for (i, track) in got.iter().enumerate() {
            assert_eq!(track.len(), total, "recorder track {i}");
        }
        let rec = |i: usize, ch: usize, f: f64| tone(&channel(&got[i][start..], ch), f, rate);
        // Strip taps are before the fader: strip 0 is heard even at -60 dB.
        near(rec(0, 0, 1000.0), 0.25, "recorder strip 0 L");
        near(rec(0, 1, 1200.0), 0.20, "recorder strip 0 R");
        assert!(rec(0, 0, 2000.0) < 0.005, "FX1 return reached strip 0 tap");
        near(rec(1, 0, 500.0), 0.20, "recorder strip 1 L");
        near(rec(1, 1, 600.0), 0.15, "recorder strip 1 R");
        near(rec(2, 0, 4000.0), 0.10, "recorder strip 2 L (VBAN)");
        near(rec(2, 1, 4200.0), 0.05, "recorder strip 2 R (VBAN)");
        near(rec(3, 0, 500.0), 0.20, "recorder A1 L strip 1");
        near(rec(3, 0, 2000.0), 0.12, "recorder A1 L FX1 return");
        near(rec(3, 0, 4000.0), 0.10, "recorder A1 L VBAN input");
        near(rec(3, 1, 600.0), 0.15, "recorder A1 R strip 1");
        near(rec(3, 1, 2200.0), 0.08, "recorder A1 R FX1 return");
        near(rec(3, 1, 4200.0), 0.05, "recorder A1 R VBAN input");
        assert!(rec(3, 0, 3000.0) < 0.005, "FX2 leaked into recorder A1");
        near(rec(4, 0, 3000.0), 0.06, "recorder B1 L FX2 return");
        near(rec(4, 0, 1500.0), 0.10, "recorder B1 L player");
        near(rec(4, 1, 3200.0), 0.04, "recorder B1 R FX2 return");
        near(rec(4, 1, 1500.0), 0.10, "recorder B1 R player");
    }

    #[test]
    fn asio_clock_keeps_external_fx_recorder_and_vban_aligned_across_pieces() {
        use echoline_io::format::Sample;
        use echoline_testkit::{channel, no_alloc, sine, tone};

        let rate = 48000.0;
        let frames = 700; // more than PIECE (512): every call mixes two pieces
        let blocks = 14;
        let total = frames * blocks;
        let (mut c, mixer) = create(State::default(), rate as f32);
        for (name, value) in [
            ("Strip[1].A1", 0.0),
            ("Strip[2].A1", 1.0),
            ("Strip[3].A1", 0.0),
            ("Strip[4].A1", 0.0),
            ("Strip[5].A1", 0.0),
            ("Strip[6].A1", 0.0),
            ("Strip[7].A1", 0.0),
            ("Strip[0].Fx1", 10.0),
            ("Strip[0].PostFx1", 0.0),
            ("Bus[0].ReturnFx1", 10.0),
            ("Patch.FxSend[0]", 5.0),
            ("Patch.FxSend[1]", 6.0),
            ("Patch.FxReturn[0]", 11.0),
            ("Patch.FxReturn[1]", 12.0),
        ] {
            c.set_by_name(name, value).unwrap();
        }
        for ch in 2..8 {
            c.set_by_name(&format!("Patch.OutA1[{ch}]"), 0.0).unwrap();
        }
        let s0l = sine(1000.0, 0.25, rate, total);
        let s0r = sine(1200.0, 0.20, rate, total);
        let fx1l = sine(2000.0, 0.12, rate, total);
        let fx1r = sine(2200.0, 0.08, rate, total);
        let zero = vec![0.0f32; total];
        let signals: [&[f32]; 12] = [
            &s0l, &s0r, &zero, &zero, &zero, &zero, &zero, &zero, &zero, &zero, &fx1l, &fx1r,
        ];
        let input_bytes: Vec<Vec<u8>> = signals.iter().map(|x| f32_bytes(x)).collect();
        let vbl = sine(4000.0, 0.10, rate, total);
        let vbr = sine(4200.0, 0.05, rate, total);
        let vban_in: Vec<Frame> = vbl
            .iter()
            .zip(&vbr)
            .map(|(&l, &r)| [l, r, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
            .collect();

        let (mut g, mut ends, mut recorder, _player) = Graph::new(mixer);
        let (mut vban_tx_in, vban_rx_in) = link(rate, rate, 1200);
        assert!(ends.vban_in[0].send(Some(VbanInSlot {
            strip: 2,
            link: vban_rx_in,
        })));
        let (vban_tx_a1, mut vban_rx_a1) = link(rate, rate, 1200);
        assert!(ends.vban_out[0].send(Some(VbanOutSlot {
            bus: 0,
            link: vban_tx_a1,
        })));
        let (tap, mut tap_reader) = crate::tap::tap(vec![0, 2, 8], 2, total * 4);
        assert!(recorder.send(Some(tap)));

        let dt = frames as f64 / rate;
        let mut out_bufs = vec![vec![0u8; frames * 4]; 8];
        let mut asio_out: Vec<Vec<Frame>> = (0..8).map(|_| Vec::with_capacity(total)).collect();
        let mut vban_a1: Vec<Frame> = Vec::with_capacity(total);
        for k in 0..blocks {
            let start = k * frames;
            let end = start + frames;
            let t = (k + 1) as f64 * dt;
            vban_tx_in.write(&vban_in[start..end], t);
            let inputs: Vec<ChannelIn<'_>> = input_bytes
                .iter()
                .map(|b| ChannelIn {
                    sample: Sample::Float32,
                    bytes: &b[start * 4..end * 4],
                })
                .collect();
            {
                let mut outputs: Vec<ChannelOut<'_>> = out_bufs
                    .iter_mut()
                    .map(|b| ChannelOut {
                        sample: Sample::Float32,
                        bytes: &mut b[..],
                    })
                    .collect();
                no_alloc(|| g.process_channels(&inputs, &mut outputs, frames, t, rate));
            }
            for (ch, buf) in out_bufs.iter().enumerate() {
                let mut tmp = vec![[0.0f32; 8]; frames];
                read_channel(Sample::Float32, buf, &mut tmp, 0);
                asio_out[ch].extend_from_slice(&tmp[..frames]);
            }
            let mut va = vec![[0.0f32; 8]; frames];
            vban_rx_a1.read(&mut va, t + dt);
            vban_a1.extend_from_slice(&va);
        }

        let start = 3600;
        let tone_at = |x: &[Frame], ch: usize, f: f64| tone(&channel(&x[start..], ch), f, rate);
        let near = |got: f64, want: f64, what: &str| {
            assert!((got - want).abs() < 0.02, "{what}: {got:.4}, expected {want:.4}");
        };
        assert_eq!(vban_a1.len(), total);
        near(tone_at(&asio_out[0], 0, 1000.0), 0.25, "A1 L strip 0");
        near(tone_at(&asio_out[0], 0, 2000.0), 0.12, "A1 L FX1 return");
        near(tone_at(&asio_out[0], 0, 4000.0), 0.10, "A1 L VBAN input");
        near(tone_at(&asio_out[1], 0, 1200.0), 0.20, "A1 R strip 0");
        near(tone_at(&asio_out[1], 0, 2200.0), 0.08, "A1 R FX1 return");
        near(tone_at(&asio_out[1], 0, 4200.0), 0.05, "A1 R VBAN input");
        near(tone_at(&asio_out[4], 0, 1000.0), 0.25, "FX1 send L");
        near(tone_at(&asio_out[5], 0, 1200.0), 0.20, "FX1 send R");
        near(tone_at(&vban_a1, 0, 1000.0), 0.25, "VBAN A1 L strip 0");
        near(tone_at(&vban_a1, 0, 2000.0), 0.12, "VBAN A1 L FX1 return");
        near(tone_at(&vban_a1, 0, 4000.0), 0.10, "VBAN A1 L VBAN input");
        near(tone_at(&vban_a1, 1, 1200.0), 0.20, "VBAN A1 R strip 0");
        near(tone_at(&vban_a1, 1, 2200.0), 0.08, "VBAN A1 R FX1 return");
        near(tone_at(&vban_a1, 1, 4200.0), 0.05, "VBAN A1 R VBAN input");

        let mut got = vec![vec![]; 3];
        while tap_reader.next(&mut got).is_some() {}
        for (i, track) in got.iter().enumerate() {
            assert_eq!(track.len(), total, "recorder track {i}");
        }
        let rec = |i: usize, ch: usize, f: f64| tone(&channel(&got[i][start..], ch), f, rate);
        near(rec(0, 0, 1000.0), 0.25, "recorder strip 0 L");
        near(rec(0, 1, 1200.0), 0.20, "recorder strip 0 R");
        near(rec(1, 0, 4000.0), 0.10, "recorder strip 2 L (VBAN)");
        near(rec(1, 1, 4200.0), 0.05, "recorder strip 2 R (VBAN)");
        near(rec(2, 0, 1000.0), 0.25, "recorder A1 L strip 0");
        near(rec(2, 0, 2000.0), 0.12, "recorder A1 L FX1 return");
        near(rec(2, 0, 4000.0), 0.10, "recorder A1 L VBAN input");
    }
}
