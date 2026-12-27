//! How much of one CPU core the mix needs. `cargo run --release --example bench [seconds]`

use echoline_mixer::params::{self, P};
use echoline_mixer::{BUSES, STRIPS, State, create};
use echoline_testkit::{noise, on_channels};
use std::time::Instant;

fn main() {
    // Seconds of audio per line; a small number for a profiler.
    let seconds: f64 = std::env::args().nth(1).map_or(5.0, |s| s.parse().expect("seconds"));
    println!(
        "{:<34}{:>8}{:>8}{:>12}{:>14}",
        "", "rate", "frames", "% of core", "slowest block"
    );
    for (label, full) in [
        ("8 strips to 8 buses", false),
        ("+ all EQ, dynamics, reverb, delay", true),
    ] {
        for (rate, frames) in [(48000.0f32, 128usize), (96000.0, 128), (192000.0, 256)] {
            let (mut c, mut m) = create(State::default(), rate);
            for id in 0..params::count() as params::Id {
                let (p, _) = params::decode(id);
                let v = match p {
                    P::StripBus => 1.0,
                    P::StripComp | P::StripGate if full => 5.0,
                    P::SendReverb | P::SendDelay | P::ReturnReverb | P::ReturnDelay if full => 5.0,
                    P::TapOn if full => 1.0,
                    P::StripEqOn | P::StripCellOn | P::BusEqOn | P::BusCellOn | P::LimTypeIn | P::LimTypeOut
                        if full =>
                    {
                        1.0
                    }
                    P::StripCellGain | P::BusCellGain | P::StripBass | P::StripMid | P::StripTreble if full => 3.0,
                    _ => continue,
                };
                c.set(id, v).unwrap();
            }
            let x: Vec<_> = (0..STRIPS as u64)
                .map(|i| on_channels(&noise(i + 1, 0.2, frames), &[0, 1, 2, 3, 4, 5, 6, 7]))
                .collect();
            let input = std::array::from_fn(|i| &x[i][..]);
            let mut out = vec![vec![[0.0; 8]; frames]; BUSES];
            let mut run = || {
                let mut it = out.iter_mut();
                let mut o = std::array::from_fn(|_| &mut it.next().unwrap()[..]);
                let t = Instant::now();
                m.process(&input, &mut o);
                t.elapsed().as_secs_f64()
            };
            while c.flush() > 0 {
                run();
            }
            for _ in 0..200 {
                run();
            }
            let blocks = (f64::from(rate) * seconds) as usize / frames;
            let times: Vec<f64> = (0..blocks).map(|_| run()).collect();
            let period = frames as f64 / f64::from(rate);
            println!(
                "{label:<34}{:>8}{frames:>8}{:>11.1}%{:>13.0}%",
                rate as u32,
                100.0 * times.iter().sum::<f64>() / (blocks as f64 * period),
                100.0 * times.iter().fold(0.0f64, |m, t| m.max(*t)) / period
            );
        }
    }
}
