//! An exclusive device whose thread is held up, with a second device on a link: the position, the
//! link and their time must recover together.

use echoline_io::link::link;
use echoline_io::position::Position;
use echoline_testkit::*;
use std::sync::atomic::Ordering::Relaxed;

#[global_allocator]
static A: CheckedAlloc = CheckedAlloc;

const RATE: f64 = 48000.0;
const SECONDS: f64 = 45.0;
/// The first seconds are for learning the difference of the clocks.
const START: f64 = 10.0;

struct Case {
    /// Frames per period of both devices, and in how many blocks they pass through the link.
    n: usize,
    blocks: usize,
    /// How long the exclusive thread is held up, in periods, after `START`.
    hold: f64,
    /// How often, four times a second.
    times: usize,
    /// When the other device's periods end, in periods after the exclusive device's.
    phase: f64,
    /// How far the position of the exclusive device lags behind, in periods.
    lag: f64,
    ppm: f64,
}

#[derive(Debug)]
struct Outcome {
    underruns: u64,
    dropped: u64,
    /// Largest correction of the speed beyond the true difference, and the one at the end, in ppm.
    worst: f64,
    end: f64,
    /// Largest delay in the link, and the difference from the wanted delay at the end, in seconds.
    delay: f64,
    off: f64,
}

/// `reads`: the exclusive device reads the link (a microphone into A1). Otherwise it writes the
/// link (A1 into another output). The sound is the number of each frame, so that the delay shows.
fn run(c: &Case, reads: bool) -> Outcome {
    let n = c.n as f64;
    let size = c.n / c.blocks;
    let target = 2 * c.n + 96;
    let (mut w, mut r) = link(RATE, RATE, target);
    let wanted = r.latency();
    let mut p = Position::new(Some(c.n));
    p.wrote(c.n);
    let mut buf = vec![[0.0f32; 8]; size];
    let other_period = n / (1.0 + c.ppm * 1e-6);
    let want = if reads { c.ppm } else { -c.ppm };
    let first = (START * RATE / n) as usize;
    let gap = (0.25 * RATE / n) as usize;
    let is_held = |k: usize| k >= first && (k - first).is_multiple_of(gap) && (k - first) / gap < c.times;
    let (mut made, mut made_at) = (0u64, 0.0f64);
    let mut o = Outcome {
        underruns: 0,
        dropped: 0,
        worst: 0.0,
        end: 0.0,
        delay: 0.0,
        off: 0.0,
    };

    // One wake-up of the writing or the reading device; `time` in seconds, for the first block.
    let mut side = |write: bool, time: f64| {
        for b in 0..c.blocks {
            let time = time + (b * size) as f64 / RATE;
            if write {
                for f in &mut buf {
                    made += 1;
                    *f = [made as f32; 8];
                }
                // Like `Graph::process` and `Input::run_once`: when the last frame arrived.
                made_at = time;
                no_alloc(|| w.write(&buf, time));
                continue;
            }
            no_alloc(|| r.read(&mut buf, time));
            if time < START - 1.0 {
                continue;
            }
            let ppm = (r.trim_ppm() - want).abs();
            (o.worst, o.end) = (o.worst.max(ppm), ppm);
            if buf[0][0] > 1e5 {
                let delay = (made as f64 - f64::from(buf[0][0])) / RATE + time - made_at;
                (o.delay, o.off) = (o.delay.max(delay), delay - wanted);
            }
        }
    };
    let (mut k, mut now, mut j) = (0usize, 0.0f64, 1usize);
    while now < SECONDS * RATE {
        let call = now.max(k as f64 * n) + if is_held(k) { c.hold * n } else { 5.0 };
        loop {
            let at = (j as f64 + c.phase) * other_period;
            if at > call {
                break;
            }
            side(reads, at / RATE);
            j += 1;
        }
        now = call;
        let waiting = p.waiting((now - c.lag * n).max(0.0));
        side(!reads, (now + waiting - n) / RATE);
        p.wrote(c.n);
        k = ((now / n).floor() as usize).max(k + 1);
    }
    o.underruns = r.stats().underruns.load(Relaxed);
    o.dropped = r.stats().dropped.load(Relaxed);
    o
}

fn each(reads: bool, holds: &[f64], times: usize, check: impl Fn(&Case, &Outcome) -> bool + Sync) {
    let group = |n: usize, blocks: usize, phase: f64| {
        let mut bad = vec![];
        for &hold in holds {
            for (lag, ppm) in [(0.0, 0.0), (0.0, 80.0), (0.7, -80.0)] {
                let c = Case {
                    n,
                    blocks,
                    hold,
                    times,
                    phase,
                    lag,
                    ppm,
                };
                let o = run(&c, reads);
                if !check(&c, &o) {
                    bad.push(format!(
                        "n {n}/{blocks}, hold {hold}, phase {phase}, lag {lag}, {ppm} ppm: {o:.4?}"
                    ));
                }
            }
        }
        bad
    };
    let bad: Vec<String> = std::thread::scope(|s| {
        let group = &group;
        let mut all = vec![];
        for (n, blocks) in [(128, 1), (144, 1), (480, 1), (480, 4)] {
            for phase in [0.1, 0.3, 0.5, 0.95] {
                all.push(s.spawn(move || group(n, blocks, phase)));
            }
        }
        all.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    assert!(bad.is_empty(), "{} bad cases:\n{}", bad.len(), bad.join("\n"));
}

const HOLDS: [f64; 9] = [0.9, 1.2, 1.6, 2.5, 2.7, 3.2, 4.2, 6.2, 20.3];

fn settled(o: &Outcome) -> bool {
    o.worst < 2999.0 && o.end < 20.0 && o.off.abs() < 0.001
}

#[test]
fn a_microphone_has_no_dropout_after_a1_was_held_up() {
    each(true, &HOLDS, 1, |c, o| {
        // Throws away what A1 missed, and nothing more.
        o.underruns == 0 && o.dropped as f64 <= (c.hold.floor() + 0.2) * c.n as f64 && settled(o)
    });
}

#[test]
fn another_output_restarts_at_most_once_after_a1_was_held_up() {
    // Once is right even for 0.9 periods: the link keeps only 2 ms in reserve.
    each(false, &HOLDS, 1, |_, o| o.underruns <= 1 && settled(o));
}

#[test]
fn many_short_misses_do_not_add_up_to_a_long_delay() {
    each(true, &[1.2, 1.6], 40, |c, o| {
        o.underruns <= 40 && o.off.abs() < 0.001 && o.delay < (2 * c.n) as f64 / RATE + 0.05
    });
}
