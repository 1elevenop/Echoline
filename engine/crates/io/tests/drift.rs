//! Simulates two devices with different clocks, like tests/cable_sim_test.c does for the cable.

use echoline_io::link::link;
use echoline_testkit::*;
use std::sync::atomic::Ordering::Relaxed;

#[global_allocator]
static A: CheckedAlloc = CheckedAlloc;

struct Sim {
    in_rate: f64,
    out_rate: f64,
    /// How much faster than claimed the source runs.
    ppm: f64,
    in_block: usize,
    out_block: usize,
    /// Latest a callback runs after its due time, in seconds.
    late: f64,
    /// Error of the timestamps, in seconds.
    stamp_error: f64,
    seconds: f64,
}

const NORMAL: Sim = Sim {
    in_rate: 48000.0,
    out_rate: 48000.0,
    ppm: 0.0,
    in_block: 144,
    out_block: 144,
    late: 0.001,
    stamp_error: 0.00001,
    seconds: 60.0,
};

struct Result {
    out: Vec<f32>,
    ppm: Vec<f64>,
    underruns: u64,
    dropped: u64,
    latency: f64,
}

/// A 1 kHz tone (on the main clock) goes through the link. Stops the source between `gap` times.
fn run(s: &Sim, gap: Option<(f64, f64)>) -> Result {
    let true_rate = s.in_rate * (1.0 + s.ppm * 1e-6);
    let delay = s.in_block as f64 + (s.out_block as f64 / s.out_rate + s.late + 2.0 * s.stamp_error) * s.in_rate + 8.0;
    let (mut w, mut r) = link(s.in_rate, s.out_rate, delay.ceil() as usize);
    let jitter = noise(5, 1.0, 4096);
    let rnd = |k: usize| f64::from(jitter[k % 4096].abs());
    let (mut wk, mut rk) = (1usize, 1usize);
    let due_w = |k: usize| (k * s.in_block) as f64 / true_rate;
    // The two devices do not start together.
    let due_r = |k: usize| 0.00123 + (k * s.out_block) as f64 / s.out_rate;
    let call_w = |k: usize| due_w(k) + s.late * rnd(k * 7);
    let call_r = |k: usize| due_r(k) + s.late * rnd(k * 13 + 1);
    let mut block = vec![[0.0; 8]; s.in_block];
    let mut buf = vec![[0.0; 8]; s.out_block];
    let mut res = Result {
        out: vec![],
        ppm: vec![],
        underruns: 0,
        dropped: 0,
        latency: r.latency(),
    };
    while due_r(rk) < s.seconds {
        if call_w(wk) <= call_r(rk) {
            let stopped = gap.is_some_and(|(a, b)| (a..b).contains(&due_w(wk)));
            if !stopped {
                for (i, f) in block.iter_mut().enumerate() {
                    let t = ((wk - 1) * s.in_block + i + 1) as f64 / true_rate;
                    *f = [(0.5 * (std::f64::consts::TAU * 1000.0 * t).sin()) as f32; 8];
                }
                let t = due_w(wk) + s.stamp_error * (rnd(wk * 3) - 0.5) * 2.0;
                no_alloc(|| w.write(&block, t));
            }
            wk += 1;
        } else {
            let t = due_r(rk) + s.stamp_error * (rnd(rk * 5) - 0.5) * 2.0;
            no_alloc(|| r.read(&mut buf, t));
            res.out.extend(buf.iter().map(|f| f[3]));
            res.ppm.push(r.trim_ppm());
            rk += 1;
        }
    }
    res.underruns = r.stats().underruns.load(Relaxed);
    res.dropped = r.stats().dropped.load(Relaxed);
    res
}

#[test]
fn drifting_clocks_stay_together_without_a_lost_frame() {
    for (name, s) in [
        ("+200 ppm", Sim { ppm: 200.0, ..NORMAL }),
        ("-200 ppm", Sim { ppm: -200.0, ..NORMAL }),
        (
            "small drift, equal blocks (slow beat)",
            Sim {
                ppm: 3.0,
                late: 0.0,
                ..NORMAL
            },
        ),
        (
            "USB 10 ms into 128 frames",
            Sim {
                ppm: 90.0,
                in_block: 480,
                out_block: 128,
                late: 0.003,
                ..NORMAL
            },
        ),
        (
            "44.1 to 48 kHz",
            Sim {
                ppm: -120.0,
                in_rate: 44100.0,
                in_block: 441,
                ..NORMAL
            },
        ),
        (
            "96 to 48 kHz",
            Sim {
                ppm: 150.0,
                in_rate: 96000.0,
                in_block: 288,
                ..NORMAL
            },
        ),
    ] {
        let r = run(&s, None);
        assert_eq!((r.underruns, r.dropped), (0, 0), "{name}");
        // After the loop has settled the tone is steady and clean.
        let tail = &r.out[r.out.len() - 48000..];
        let dirt = db(residual(tail, 1000.0, s.out_rate) / 0.5);
        assert!(dirt < -60.0, "{name}: noise and wobble {dirt:.1} dB");
        let ppm = &r.ppm[r.ppm.len() * 2 / 3..];
        let (lo, hi) = ppm.iter().fold((f64::MAX, f64::MIN), |(l, h), &p| (l.min(p), h.max(p)));
        assert!(
            (lo - s.ppm).abs() < 5.0 && (hi - s.ppm).abs() < 5.0,
            "{name}: correction {lo:.1} to {hi:.1} ppm"
        );
        // The speed never jumps: under 20 ppm per block, even while it settles.
        let jump = r.ppm.windows(2).fold(0.0f64, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(jump < 20.0, "{name}: speed jump {jump:.1} ppm");
        println!(
            "{name}: delay {:.2} ms, noise {dirt:.1} dB, largest step {jump:.2} ppm",
            r.latency * 1000.0
        );
    }
}

#[test]
fn the_delay_is_what_it_says() {
    let s = Sim {
        ppm: 200.0,
        seconds: 40.0,
        ..NORMAL
    };
    let r = run(&s, None);
    // Compare the phase of the output with the source tone, delayed by the promised latency.
    // Output frame n of a block that is due at time t plays at t + n / rate.
    let start = r.out.len() - 48000;
    let shift = 0.00123 + s.out_block as f64 / s.out_rate - r.latency;
    let err: f64 = (0..48000)
        .map(|i| {
            let t = (start + i) as f64 / s.out_rate + shift;
            let want = 0.5 * (std::f64::consts::TAU * 1000.0 * t).sin();
            (f64::from(r.out[start + i]) - want).powi(2)
        })
        .sum::<f64>();
    let rms = (err / 48000.0).sqrt();
    // One frame of error would be 0.046.
    assert!(rms < 0.05, "off by {:.2} frames", rms / 0.046);
}

#[test]
fn a_source_that_stops_and_returns_plays_again() {
    let r = run(
        &Sim {
            ppm: 100.0,
            seconds: 40.0,
            ..NORMAL
        },
        Some((15.0, 18.0)),
    );
    assert_eq!(r.underruns, 1);
    let at = |t: f64| &r.out[(t * 48000.0) as usize..][..4800];
    assert_eq!(peak(at(16.0)), 0.0);
    assert!(peak(at(18.5)) > 0.49);
    assert!(db(residual(at(39.0), 1000.0, 48000.0) / 0.5) < -50.0);
}
