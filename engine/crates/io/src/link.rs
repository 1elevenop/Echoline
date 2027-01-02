//! A link between two devices that run on different clocks.
//!
//! Two sound devices never run at exactly the same speed: "48000 Hz" is a little different on each
//! (up to about ±200 ppm). A plain buffer between them slowly runs empty or full. The link reads
//! a tiny bit faster or slower, so the delay stays constant.
//!
//! The delay is measured from timestamps, not from how full the buffer is. The fill level jumps by
//! a whole block at every callback; with two equal block sizes that turns into a slow, large wave
//! that a control loop would follow.

use crate::sinc::Sinc;
use echoline_dsp::gain::Ramp;
use echoline_dsp::{CHANNELS, Frame};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// "Frame number `total` arrived at `time`."
#[derive(Clone, Copy)]
struct Stamp {
    total: u64,
    time: f64,
}

/// Counts of problems since the start.
#[derive(Default)]
pub struct LinkStats {
    /// The buffer ran empty (the source was late or stopped).
    pub underruns: AtomicU64,
    /// Frames thrown away: the reader stopped or was very late.
    pub dropped: AtomicU64,
}

/// The source device's side.
pub struct LinkWriter {
    ring: Producer<Frame>,
    stamps: Producer<Stamp>,
    total: u64,
    stats: Arc<LinkStats>,
}

/// The side that runs on the main clock.
pub struct LinkReader {
    ring: Consumer<Frame>,
    stamps: Consumer<Stamp>,
    last: Option<Stamp>,
    sinc: Sinc,
    /// Input rate / output rate as the devices claim it.
    nominal: f64,
    in_rate: f64,
    out_rate: f64,
    /// Correction, near 1.
    trim: f64,
    drift: f64,
    error: f64,
    /// For how many seconds in a row the delay is far from the one before (see `JUMP`).
    jumped: f64,
    target: f64,
    read: u64,
    pos: f64,
    running: bool,
    fade: Ramp,
    stats: Arc<LinkStats>,
}

/// Largest correction, 0.3 %: much more than real devices need, too little to hear as pitch.
const MAX_TRIM: f64 = 0.003;
/// How fast the loop reacts, in 1/seconds. Slow enough that the speed changes are inaudible.
const SPEED: f64 = 0.5;
/// A delay that changes by more than this, in seconds, is no drift: one of the devices missed
/// periods. Steering that away would take many seconds and end in new dropouts.
const JUMP: f64 = 0.005;
/// A delay this far off, in seconds, is wrong even when it got there in small steps.
const FAR: f64 = 0.02;

/// Makes a link. `delay_frames` (at the input rate) must cover one block of each side plus the
/// worst lateness of a callback.
pub fn link(in_rate: f64, out_rate: f64, delay_frames: usize) -> (LinkWriter, LinkReader) {
    let (ring_in, ring_out) = RingBuffer::new(delay_frames * 4 + 4096);
    let (stamp_in, stamp_out) = RingBuffer::new(1024);
    let stats = Arc::new(LinkStats::default());
    let nominal = in_rate / out_rate;
    (
        LinkWriter {
            ring: ring_in,
            stamps: stamp_in,
            total: 0,
            stats: stats.clone(),
        },
        LinkReader {
            ring: ring_out,
            stamps: stamp_out,
            last: None,
            sinc: Sinc::new(nominal),
            nominal,
            in_rate,
            out_rate,
            trim: 1.0,
            drift: 0.0,
            error: 0.0,
            jumped: 0.0,
            target: delay_frames as f64,
            read: 0,
            pos: 0.0,
            running: false,
            fade: Ramp::new(0.0, out_rate as f32),
            stats,
        },
    )
}

impl LinkWriter {
    pub fn stats(&self) -> Arc<LinkStats> {
        self.stats.clone()
    }

    /// Adds a block. `time` is when its last frame arrived, in seconds on the clock that the
    /// reader uses too (QPC). Never waits.
    pub fn write(&mut self, block: &[Frame], time: f64) {
        for (i, f) in block.iter().enumerate() {
            if self.ring.push(*f).is_err() {
                self.stats.dropped.fetch_add((block.len() - i) as u64, Relaxed);
                break;
            }
            self.total += 1;
        }
        // A full stamp queue means that nobody reads; the reader needs only the newest one.
        let _ = self.stamps.push(Stamp {
            total: self.total,
            time,
        });
    }
}

impl LinkReader {
    pub fn stats(&self) -> &LinkStats {
        &self.stats
    }

    /// Speed correction now, in ppm.
    pub fn trim_ppm(&self) -> f64 {
        (self.trim - 1.0) * 1e6
    }

    /// Input to output delay in seconds while running.
    pub fn latency(&self) -> f64 {
        (self.target + self.sinc.latency()) / self.in_rate
    }

    /// Fills a block; silence while the source is not running. `time` as in [`LinkWriter::write`].
    pub fn read(&mut self, out: &mut [Frame], time: f64) {
        while let Ok(s) = self.stamps.pop() {
            self.last = Some(s);
        }
        let Some(last) = self.last else {
            out.fill([0.0; CHANNELS]);
            return;
        };
        // How many frames the source has made up to now, and how far behind that we are.
        let made = last.total as f64 + (time - last.time) * self.in_rate;
        let delay = made - (self.read as f64 + self.pos);
        let off = delay - self.target;
        let far = (off - self.error).abs() > JUMP * self.in_rate || off.abs() > FAR * self.in_rate;
        self.jumped = if self.running && far {
            self.jumped + out.len() as f64 / self.out_rate
        } else {
            0.0
        };
        // A device can report one wrong time for a whole period, and a period can come here in
        // several blocks. `target` covers a period of both sides, so twice that is long enough.
        let jump = self.jumped * self.in_rate > 2.0 * self.target;
        let need = (out.len() as f64 * self.nominal * (1.0 + MAX_TRIM)) as usize + 2;

        if jump && off < 0.0 {
            // The source missed periods, so too little is left: wait until there is enough again.
            self.stats.underruns.fetch_add(1, Relaxed);
            self.running = false;
            self.pos = 0.0;
        }
        if !self.running {
            if delay < self.target || self.ring.slots() < need {
                out.fill([0.0; CHANNELS]);
                return;
            }
            // Start exactly at the wanted delay.
            let skip = ((delay - self.target) as usize).min(self.ring.slots() - need);
            for _ in 0..skip {
                let _ = self.ring.pop();
            }
            self.read += skip as u64;
            self.sinc.clear();
            self.error = 0.0;
            self.jumped = 0.0;
            self.running = true;
            self.fade = self.fade.restarted(0.0);
            self.fade.set(1.0);
        } else if jump {
            // The reader missed periods or slept (standby, debugger): drop what is too old.
            let skip = ((delay - self.target) as usize).min(self.ring.slots().saturating_sub(need));
            for _ in 0..skip {
                let _ = self.ring.pop();
            }
            self.read += skip as u64;
            self.stats.dropped.fetch_add(skip as u64, Relaxed);
            self.error = 0.0;
            self.jumped = 0.0;
            self.fade = self.fade.restarted(0.0);
            self.fade.set(1.0);
        } else if self.jumped == 0.0 {
            self.steer(off, out.len() as f64 / self.out_rate);
        }

        let step = self.nominal * self.trim;
        for f in out.iter_mut() {
            if self.running {
                self.pos += step;
                while self.pos >= 1.0 {
                    match self.ring.pop() {
                        Ok(x) => {
                            self.sinc.push(x);
                            self.read += 1;
                            self.pos -= 1.0;
                        }
                        Err(_) => {
                            self.stats.underruns.fetch_add(1, Relaxed);
                            self.running = false;
                            self.pos = 0.0;
                            break;
                        }
                    }
                }
            }
            *f = if self.running {
                self.sinc.at(self.pos)
            } else {
                [0.0; CHANNELS]
            };
        }
        self.fade.apply(out);
    }

    /// A PI loop with critical damping: the delay error goes to zero, and `drift` learns the
    /// speed difference of the two clocks. `drift` stays when the link restarts.
    fn steer(&mut self, error: f64, dt: f64) {
        // Late timestamps make the error jump about; smooth them over 0.2 s.
        self.error += (error - self.error) * (dt / 0.2).min(1.0);
        let p = SPEED * self.error / self.in_rate;
        // At the limit the error says nothing about the clocks, so do not learn from it.
        if (self.drift + p).abs() < MAX_TRIM {
            self.drift = (self.drift + SPEED / 4.0 * p * dt).clamp(-MAX_TRIM, MAX_TRIM);
        }
        self.trim = 1.0 + (self.drift + p).clamp(-MAX_TRIM, MAX_TRIM);
    }
}
