//! What the clock thread runs: device inputs → mixer → device outputs and the recorder.

use crate::player::PlayerReader;
use crate::tap::Tap;
use echoline_dsp::{CHANNELS, Frame};
use echoline_io::link::{LinkReader, LinkWriter};
use echoline_mixer::{BUSES, Mixer, STRIPS, Taps};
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
    player: Slot<PlayerReader>,
    from: Vec<Vec<Frame>>,
    to: Vec<Vec<Frame>>,
    player_buf: Vec<Frame>,
    taps: Taps,
}

pub struct GraphEnds {
    pub inputs: Vec<SlotEnd<LinkReader>>,
    pub outputs: Vec<SlotEnd<LinkWriter>>,
}

impl Graph {
    pub fn new(mixer: Mixer) -> (Self, GraphEnds, SlotEnd<Tap>, SlotEnd<PlayerReader>) {
        let (recorder, recorder_end) = slot();
        let (player, player_end) = slot();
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
                player,
                from: silent(),
                to: silent(),
                player_buf: vec![[0.0; CHANNELS]; PIECE],
                taps: Taps::new(PIECE),
            },
            ends,
            recorder_end,
            player_end,
        )
    }

    /// Mixes one block for A1. `time` is "now" on the clock's device. Never allocates or waits.
    pub fn process(&mut self, a1: &mut [Frame], time: f64, rate: f64) {
        self.inputs.iter_mut().for_each(Slot::update);
        self.outputs.iter_mut().for_each(Slot::update);
        self.recorder.update();
        self.player.update();
        let mut time = time;
        for part in a1.chunks_mut(PIECE) {
            let n = part.len();
            for (slot, x) in self.inputs.iter_mut().zip(&mut self.from) {
                match &mut slot.now {
                    Some(link) => link.read(&mut x[..n], time),
                    None => x[..n].fill([0.0; CHANNELS]),
                }
            }
            let input: [&[Frame]; STRIPS] = std::array::from_fn(|i| &self.from[i][..n]);
            let mut it = self.to.iter_mut();
            let mut output: [&mut [Frame]; BUSES] =
                std::array::from_fn(|_| &mut it.next().expect("one buffer per bus")[..n]);
            let player = match &mut self.player.now {
                Some(p) => p.read(&mut self.player_buf[..n]).then_some(&self.player_buf[..n]),
                None => None,
            };
            let taps = self.recorder.now.is_some().then_some(&mut self.taps);
            self.mixer.process_with_player(&input, player, &mut output, taps);
            part.copy_from_slice(output[0]);
            if let Some(tap) = &mut self.recorder.now {
                tap.push(&self.taps, &self.to, n, rate as u32);
            }
            time += n as f64 / rate;
            for (slot, x) in self.outputs.iter_mut().zip(&self.to) {
                if let Some(link) = &mut slot.now {
                    link.write(&x[..n], time);
                }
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
}
