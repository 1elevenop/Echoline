//! Simulation of the virtual ASIO link across equal/unequal block sizes, uneven A1 blocks,
//! high DAW CPU load (up to 90%), and >2048-frame engine blocks.

use echoline_asio_link::{ClientShm, EngineLink, daw_step, slot_state};
use echoline_dsp::Frame;
use std::sync::atomic::Ordering::Relaxed;

struct Case {
    e_blocks: &'static [usize],
    d: usize,
    load: f64,
    ticks: usize,
}

fn simulate(c: &Case) -> (u64, usize, usize, usize) {
    let mut shm = Box::new(ClientShm::default());
    shm.state.store(slot_state::ACTIVE, Relaxed);
    shm.daw_block.store(c.d as u32, Relaxed);
    let e_max = *c.e_blocks.iter().max().unwrap();
    let mut link = EngineLink::new();

    let mut next_sent: u64 = 1;
    let mut daw_in = vec![[0.0f32; 8]; c.d];
    let mut daw_busy_until: f64 = -1.0;
    let mut daw_pending_out: Option<Vec<Frame>> = None;

    let mut now = 0.0f64;
    let mut expected_back: Option<u64> = None;
    let mut lost = 0usize;
    let mut repeated = 0usize;
    let mut delays = Vec::new();
    let mut armed_seen = false;

    for tick in 0..c.ticks {
        let e = c.e_blocks[tick % c.e_blocks.len()];
        now += e as f64;

        // Complete any DAW callback(s) whose CPU work finished before `now`.
        loop {
            if let Some(pending) = daw_pending_out.take() {
                if daw_busy_until <= now {
                    shm.from_daw.write(&pending);
                } else {
                    daw_pending_out = Some(pending);
                    break;
                }
            }
            if shm.to_daw.available() >= c.d {
                assert!(daw_step(&mut shm, &mut daw_in, &[]));
                // Any block already waiting in `to_daw` starts right when the previous block finished.
                let finish = daw_busy_until + c.d as f64 * c.load;
                if finish <= now {
                    shm.from_daw.write(&daw_in);
                    daw_busy_until = finish;
                } else {
                    daw_busy_until = finish;
                    daw_pending_out = Some(daw_in.clone());
                    break;
                }
            } else {
                break;
            }
        }

        let mut bus_out = vec![[0.0f32; 8]; e];
        for f in &mut bus_out {
            *f = [next_sent as f32; 8];
            next_sent += 1;
        }
        let mut back = vec![[0.0f32; 8]; e];
        let wake = link.exchange(&mut shm, &bus_out, &mut back, e_max);

        for (i, f) in back.iter().enumerate() {
            let v = f[0] as u64;
            if v == 0 {
                assert!(
                    !armed_seen,
                    "dropout after arming at tick {tick} (e={:?}, d={}, avail={}, target={}, late={})",
                    c.e_blocks,
                    c.d,
                    shm.from_daw.available(),
                    link.delay_frames(),
                    shm.late_blocks.load(Relaxed)
                );
            } else {
                armed_seen = true;
                if let Some(exp) = expected_back {
                    if v > exp {
                        lost += (v - exp) as usize;
                    } else if v < exp {
                        repeated += (exp - v) as usize;
                    }
                }
                expected_back = Some(v + 1);
                let frame_sent = next_sent - e as u64 + i as u64;
                delays.push((frame_sent - v) as usize);
            }
        }

        // If `to_daw` just crossed `c.d` at `now` and the DAW was idle, start the DAW now.
        if wake && daw_pending_out.is_none() && shm.to_daw.available() >= c.d {
            assert!(daw_step(&mut shm, &mut daw_in, &[]));
            let finish = now.max(daw_busy_until) + c.d as f64 * c.load;
            daw_busy_until = finish;
            daw_pending_out = Some(daw_in.clone());
        }
    }

    assert!(armed_seen, "link never armed");
    let min_d = *delays.iter().min().unwrap();
    let max_d = *delays.iter().max().unwrap();
    (shm.late_blocks.load(Relaxed), lost, repeated, max_d - min_d)
}

#[test]
fn link_keeps_constant_delay_and_zero_dropouts_across_block_sizes_and_loads() {
    let cases = [
        Case {
            e_blocks: &[128],
            d: 128,
            load: 0.90,
            ticks: 2000,
        },
        Case {
            e_blocks: &[480],
            d: 512,
            load: 0.90,
            ticks: 2000,
        },
        Case {
            e_blocks: &[512],
            d: 128,
            load: 0.90,
            ticks: 2000,
        },
        Case {
            e_blocks: &[144],
            d: 256,
            load: 0.90,
            ticks: 2000,
        },
        Case {
            e_blocks: &[144, 145, 143, 288, 144],
            d: 512,
            load: 0.85,
            ticks: 2000,
        },
        Case {
            e_blocks: &[2560],
            d: 128,
            load: 0.80,
            ticks: 500,
        },
        Case {
            e_blocks: &[64],
            d: 2048,
            load: 0.90,
            ticks: 4000,
        },
    ];
    for c in cases {
        let (late, lost, repeated, jitter) = simulate(&c);
        assert_eq!(
            (late, lost, repeated, jitter),
            (0, 0, 0, 0),
            "blocks={:?} d={} load={}: late={late} lost={lost} rep={repeated} jitter={jitter}",
            c.e_blocks,
            c.d,
            c.load
        );
    }
}
