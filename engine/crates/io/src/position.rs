//! How much sound still waits in a playback device: the frames we wrote minus the frames it played.

/// Counts the written frames of one playback device.
pub struct Position {
    written: u64,
    /// Exclusive mode: frames per period. The device plays on when we are late.
    period: Option<u64>,
    /// Exclusive mode: what waits at a wake-up that is on time. That is one period plus the time a
    /// frame needs from the buffer to the speaker, which many devices include in their position.
    level: f64,
    /// The first wake-ups, to learn `level`.
    calls: usize,
    seen: [f64; LEARN],
    /// Times the device played everything it had before we came.
    pub underruns: u64,
}

/// Wake-ups to ignore after the start (some devices report 0 for a while), and to learn from.
const SKIP: usize = 16;
const LEARN: usize = 16;

impl Position {
    /// `period` in exclusive mode only. In shared mode Windows stops counting while it has nothing
    /// to play, so there is nothing to correct.
    pub fn new(period: Option<usize>) -> Self {
        Self {
            written: 0,
            period: period.map(|p| p as u64),
            level: period.unwrap_or(0) as f64,
            calls: 0,
            seen: [0.0; LEARN],
            underruns: 0,
        }
    }

    pub fn wrote(&mut self, frames: usize) {
        self.written += frames as u64;
    }

    /// Frames that still wait in the buffer when the device has played `played` frames. Call it
    /// once per wake-up, before `wrote`. In exclusive mode the time from the buffer to the speaker does not count, so
    /// this is one period at a wake-up that is on time, on every device.
    pub fn waiting(&mut self, played: f64) -> f64 {
        let waiting = self.written as f64 - played;
        let Some(period) = self.period else {
            self.underruns += u64::from(waiting <= 0.0);
            return waiting;
        };
        let n = period as f64;
        // How many periods late we are. After a miss, step over the periods that the device played
        // without us. If the signal for one of them was still pending, we are called for it after
        // all, and are then a period ahead: step back. Halfway, so that jitter does nothing.
        // Nothing left is a miss for certain, even when `level` is a few frames off.
        let empty = if waiting <= 0.0 { 1.0 - waiting / n } else { f64::MIN };
        let late = ((self.level - waiting) / n).max(empty);
        let learned = self.calls >= SKIP + LEARN;
        if late >= 1.0 {
            self.underruns += 1;
            self.written += late.floor() as u64 * period;
        } else if learned && late < -0.5 {
            self.written = self.written.saturating_sub((-late - 0.5).ceil() as u64 * period);
        }
        let waiting = self.written as f64 - played;
        if !learned {
            if let Some(i) = self.calls.checked_sub(SKIP) {
                self.seen[i] = waiting;
            }
            self.calls += 1;
            if self.calls == SKIP + LEARN {
                self.seen.sort_unstable_by(f64::total_cmp);
                self.level = self.seen[LEARN / 2];
            }
            // Not known yet how far the position lags: take this wake-up as on time.
            return n;
        }
        waiting - (self.level - n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[global_allocator]
    static A: echoline_testkit::CheckedAlloc = echoline_testkit::CheckedAlloc;

    const N: usize = 144;
    /// Frames that every normal wake-up is late here. It cannot be told apart from a lag.
    const LATE: f64 = 5.0;
    const CLOSE: f64 = LATE + 1e-6;

    /// An exclusive device that asks for a period every `N` frames through an auto-reset event:
    /// signals that come while the thread is held up merge into one. `late(k)` = how long the
    /// thread takes after signal `k`. `read(k)` = error of the position the device reports.
    /// Returns the underruns and, per call, the signal it answers and the error of `waiting`.
    fn run(signals: usize, late: impl Fn(usize) -> f64, read: impl Fn(usize) -> f64) -> (u64, Vec<(usize, f64)>) {
        let n = N as f64;
        let mut p = Position::new(Some(N));
        p.wrote(N);
        let mut calls = vec![];
        let (mut k, mut now) = (0, 0.0f64);
        while k < signals {
            now = now.max(k as f64 * n) + late(k);
            // The period that plays now is the last one with sound in it.
            let playing = (now / n).floor();
            let waiting = echoline_testkit::no_alloc(|| p.waiting(now + read(k)));
            calls.push((k, waiting - ((playing + 1.0) * n - now)));
            p.wrote(N);
            k = (playing as usize).max(k + 1);
        }
        (p.underruns, calls)
    }

    fn hold(periods: f64) -> impl Fn(usize) -> f64 {
        move |k| if k == 100 { periods * N as f64 } else { LATE }
    }

    #[test]
    fn a_late_wake_up_is_no_dropout() {
        let (underruns, calls) = run(1000, hold(0.9), |_| 0.0);
        assert_eq!(underruns, 0);
        assert!(calls.iter().all(|c| c.1.abs() < CLOSE));
    }

    #[test]
    fn missed_periods_count_once_and_the_position_recovers() {
        for periods in [1.1, 1.5, 1.9, 2.1, 2.5, 3.5, 7.2, 60.0] {
            let (underruns, calls) = run(1000, hold(periods), |_| 0.0);
            assert_eq!(underruns, 1, "held up for {periods} periods");
            // The late call itself knows the right position, and so does everyone from the second
            // normal wake-up on.
            for (k, error) in calls.iter().filter(|c| c.0 <= 100 || c.0 > 102 + periods as usize) {
                assert!(
                    error.abs() < CLOSE,
                    "held up for {periods} periods, signal {k}: {error}"
                );
            }
        }
    }

    #[test]
    fn many_misses_do_not_add_up() {
        let late = |k: usize| if k % 50 == 49 { 2.5 * N as f64 } else { LATE };
        let (underruns, calls) = run(10_000, late, |_| 0.0);
        assert_eq!(underruns, 200);
        assert!(calls.last().unwrap().1.abs() < CLOSE);
    }

    #[test]
    fn a_position_that_jitters_changes_nothing() {
        let read = |k: usize| [-3.0, 0.0, 2.0, -1.0, 3.0][k % 5];
        let (underruns, calls) = run(10_000, |_| 0.0, read);
        assert_eq!(underruns, 0);
        assert!(calls.iter().all(|c| c.1.abs() < 3.5));
    }

    #[test]
    fn a_position_that_lags_makes_no_false_dropouts_and_hides_no_real_one() {
        for lag in [0.3, 0.6, 0.7, 1.0, 1.6, 2.4] {
            let lag = lag * N as f64;
            // Late, but in time.
            let late = |k: usize| if k % 50 == 49 { 0.9 * N as f64 } else { LATE };
            let (underruns, calls) = run(1000, late, |_| -lag);
            assert_eq!(underruns, 0, "lag {lag}");
            assert!(calls.iter().all(|c| c.1.abs() < CLOSE), "lag {lag}");
            // Just too late.
            let (underruns, calls) = run(1000, hold(1.2), |_| -lag);
            assert_eq!(underruns, 1, "lag {lag}");
            assert!(calls.last().unwrap().1.abs() < CLOSE, "lag {lag}");
        }
    }

    #[test]
    fn shared_mode_is_not_corrected() {
        let mut p = Position::new(None);
        p.wrote(960);
        assert_eq!(p.waiting(10.0), 950.0);
        assert_eq!(p.waiting(960.0), 0.0);
        assert_eq!(p.underruns, 1);
        p.wrote(480);
        assert_eq!(p.waiting(960.0), 480.0);
        assert_eq!(p.underruns, 1);
    }
}
