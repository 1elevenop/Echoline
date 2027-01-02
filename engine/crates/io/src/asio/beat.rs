//! Block times of a driver that only calls "next block".
//!
//! The calls come late by a changing amount, but the device behind them is steady. `Beat` follows
//! the calls slowly, so that the links to other devices see the device's clock and not the
//! lateness of a thread. It also finds blocks that the driver left out.

use std::f64::consts::{SQRT_2, TAU};

/// How fast the clock follows, in Hz, after the first seconds.
const FOLLOW: f64 = 0.1;
/// A device's clock is never further than this from its rate.
const MAX_DRIFT: f64 = 0.002;
/// How long the calls must stay away from the beat before the beat moves, in seconds.
const WATCH: f64 = 0.05;
/// After a gap this long nobody waits for the calls to catch up.
const PAUSE: f64 = 0.5;

pub struct Beat {
    nominal: f64,
    period: f64,
    /// The time of the last block. `None` before the first one.
    time: Option<f64>,
    blocks: u64,
    /// The errors nearest to the beat since `watched` began: all of them late, or all early.
    nearest: f64,
    watched: u32,
    missed: u64,
}

impl Beat {
    pub fn new(frames: usize, rate: f64) -> Self {
        let nominal = frames as f64 / rate;
        Self {
            nominal,
            period: nominal,
            time: None,
            blocks: 0,
            nearest: 0.0,
            watched: 0,
            missed: 0,
        }
    }

    /// Forgets the clock, for a driver that lost it. Keeps the number of missed blocks.
    pub fn restart(&mut self) {
        let missed = self.missed;
        *self = Self {
            period: self.nominal,
            time: None,
            blocks: 0,
            nearest: 0.0,
            watched: 0,
            ..*self
        };
        self.missed = missed;
    }

    /// Blocks that never came.
    pub fn missed(&self) -> u64 {
        self.missed
    }

    /// The driver called at `now` (seconds). Returns the time of this block on the device's clock.
    pub fn block(&mut self, now: f64) -> f64 {
        let Some(last) = self.time else {
            self.time = Some(now);
            return now;
        };
        self.blocks += 1;
        let mut time = last + self.period;
        let mut error = now - time;
        let half = self.period * 0.5;
        if error.abs() <= half {
            self.watched = 0;
        } else {
            // One late call says nothing: the next ones may catch up. If all calls stay away on
            // the same side, the nearest one shows how far the device really is.
            if self.watched == 0 || (self.nearest > 0.0) != (error > 0.0) {
                (self.watched, self.nearest) = (0, error);
            } else if error.abs() < self.nearest.abs() {
                self.nearest = error;
            }
            self.watched += 1;
            if error > PAUSE || f64::from(self.watched) >= (WATCH / self.nominal).clamp(4.0, 64.0) {
                let moved = if self.nearest > 0.0 {
                    let blocks = (self.nearest / self.period).round().max(1.0);
                    self.missed += blocks as u64;
                    blocks * self.period
                } else {
                    self.nearest
                };
                time += moved;
                error -= moved;
                self.watched = 0;
            }
        }
        if error.abs() <= half {
            let speed = (1.0 / (1.0 + self.blocks as f64 * self.nominal)).max(FOLLOW);
            let w = TAU * speed * self.nominal;
            // At very long blocks the loop must stay stable.
            let w = w.min(0.5);
            time += SQRT_2 * w * error;
            let limit = self.nominal * MAX_DRIFT;
            self.period = (self.period + w * w * error).clamp(self.nominal - limit, self.nominal + limit);
        }
        self.time = Some(time);
        time
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_testkit::noise;

    /// (frames, how late a call can be in seconds)
    const CASES: [(usize, f64); 5] = [(32, 0.0005), (64, 0.001), (128, 0.002), (480, 0.002), (2048, 0.002)];

    /// Lateness between 0 and `max`.
    fn late(seed: u64, max: f64, n: usize) -> Vec<f64> {
        noise(seed as _, 0.5, n)
            .iter()
            .map(|x| (f64::from(*x) + 0.5) * max)
            .collect()
    }

    #[test]
    fn follows_the_device_and_not_the_late_calls() {
        for (frames, max) in CASES {
            for drift in [-200e-6, 0.0, 200e-6] {
                let real = frames as f64 / 48000.0 * (1.0 + drift);
                let n = (60.0 / real) as usize;
                let mut beat = Beat::new(frames, 48000.0);
                let errors: Vec<f64> = late(3, max, n)
                    .iter()
                    .enumerate()
                    .map(|(k, late)| beat.block(100.0 + k as f64 * real + late) - (100.0 + k as f64 * real))
                    .skip((20.0 / real) as usize)
                    .collect();
                let mean = errors.iter().sum::<f64>() / errors.len() as f64;
                let worst = errors.iter().map(|e| (e - mean).abs()).fold(0.0, f64::max);
                assert!((-0.0001..max).contains(&mean), "{frames} {drift}: mean {mean}");
                // Long blocks give few calls to average, but 1% of a block is still little.
                assert!(worst < (real * 0.01).max(0.0003), "{frames} {drift}: {worst}");
                assert_eq!(beat.missed(), 0, "{frames} {drift}");
            }
        }
    }

    #[test]
    fn counts_missing_blocks_and_stays_on_the_device() {
        for (frames, max) in CASES {
            for gap in [1, 2, 7] {
                let real = frames as f64 / 48000.0;
                let mut beat = Beat::new(frames, 48000.0);
                let n = (30.0 / real) as usize;
                let mut last = 0.0;
                for (k, late) in late(5, max.min(real * 0.4), n).iter().enumerate() {
                    let k = if k > n / 2 { k + gap } else { k };
                    let at = k as f64 * real;
                    last = beat.block(at + late) - at;
                }
                assert_eq!(beat.missed(), gap as u64, "{frames} {gap}");
                assert!((-0.0002..max + 0.0002).contains(&last), "{frames} {gap}: {last}");
            }
        }
    }

    #[test]
    fn calls_that_catch_up_are_not_missing() {
        // The thread stands still for 30 ms; then all its calls come at once.
        for frames in [64, 128, 480] {
            let real = frames as f64 / 48000.0;
            let mut beat = Beat::new(frames, 48000.0);
            for k in 0..(20.0 / real) as usize {
                let at = k as f64 * real;
                let now = if (10.0..10.03).contains(&at) {
                    10.03 + (at - 10.0) * 0.01
                } else {
                    at
                };
                let error = beat.block(now) - at;
                assert!(error.abs() < 0.001, "{frames} at {at}: {error}");
            }
            assert_eq!(beat.missed(), 0, "{frames}");
        }
    }

    #[test]
    fn a_long_pause_and_a_restart_begin_again() {
        let mut beat = Beat::new(480, 48000.0);
        (0..100).for_each(|k| _ = beat.block(f64::from(k) * 0.01));
        assert!((beat.block(8.99) - 8.99).abs() < 0.001);
        assert_eq!(beat.missed(), 799);
        beat.restart();
        assert_eq!(beat.block(3.0), 3.0);
        assert!((beat.block(3.01) - 3.01).abs() < 1e-9);
        assert_eq!(beat.missed(), 799);
    }

    #[test]
    fn a_late_first_call_is_forgotten() {
        let mut beat = Beat::new(128, 48000.0);
        let real = 128.0 / 48000.0;
        beat.block(0.02);
        let last = (1..2000)
            .map(|k| beat.block(f64::from(k) * real) - f64::from(k) * real)
            .last();
        assert!(last.unwrap().abs() < 0.0001, "{last:?}");
        assert_eq!(beat.missed(), 0);
    }
}
