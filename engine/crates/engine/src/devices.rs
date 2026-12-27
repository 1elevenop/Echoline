//! The threads that run WASAPI devices.

use crate::asio::{AsioConfig, run_asio_clock};
use crate::config::{DeviceChoice, FIRST_BUS};
use crate::core::{Shared, SlotStatus, lock, run_internal_clock};
use crate::graph::{Graph, SlotEnd};
use echoline_io::asio::win::open_com;
use echoline_io::link::{LinkReader, LinkStats, LinkWriter, link};
use echoline_io::wasapi::{AudioThread, Input, Options, Output};
use std::sync::Arc;
use std::sync::atomic::Ordering::*;
use std::time::Duration;

/// Time between two tries to open a device that is not there.
const RETRY: Duration = Duration::from_secs(1);
/// How late a thread may run without a dropout.
const LATE_SECONDS: f64 = 0.002;

fn options(d: &DeviceChoice) -> Options {
    Options {
        period_ms: d.period_ms,
        exclusive: d.exclusive,
    }
}

fn running(s: &Shared, slot: usize, rate: u32, latency: f64, link: Option<Arc<LinkStats>>) {
    *lock(&s.slots[slot].status) = SlotStatus {
        text: "running".into(),
        rate,
        latency_ms: latency * 1000.0,
        link,
    };
}

fn enter(s: &Shared, slot: usize) -> Option<AudioThread> {
    AudioThread::enter()
        .map_err(|e| s.set_status(slot, &format!("Windows audio does not start: {}", e.message())))
        .ok()
}

/// Opens and runs the slot's device again and again. `run` returns when the device fails, the
/// choice changes, or the clock changes.
fn keep_running(
    s: &Shared,
    slot: usize,
    mut run: impl FnMut(&DeviceChoice, &dyn Fn() -> bool) -> windows::core::Result<()>,
) {
    let Some(_thread) = enter(s, slot) else { return };
    let me = &s.slots[slot];
    while !s.stopping() {
        let generation = me.generation.load(Acquire);
        let Some(choice) = lock(&me.choice).clone() else {
            s.set_status(slot, "off");
            std::thread::park(); // `Engine::choose` and `ask_to_stop` wake us
            continue;
        };
        let epoch = s.epoch.load(Acquire);
        let go_on = || !s.stopping() && me.generation.load(Acquire) == generation && s.epoch.load(Acquire) == epoch;
        if let Err(e) = run(&choice, &go_on) {
            s.set_status(slot, &format!("waiting for the device: {}", e.message()));
            if go_on() {
                std::thread::park_timeout(RETRY);
            }
        }
    }
}

pub fn input_thread(s: &Shared, slot: usize, mut end: SlotEnd<LinkReader>) {
    keep_running(s, slot, |choice, go_on| {
        let r = (|| {
            let mut device = Input::open(&choice.id, &options(choice))?;
            let rate = f64::from(device.format().rate);
            let (mix_rate, block) = (f64::from(s.rate.load(Relaxed)), f64::from(s.block.load(Relaxed)));
            let delay = device.period() as f64 + (block / mix_rate + LATE_SECONDS) * rate;
            let (mut writer, reader) = link(rate, mix_rate, delay.ceil() as usize);
            running(s, slot, device.format().rate, reader.latency(), Some(writer.stats()));
            end.send(Some(reader));
            device.start()?;
            while go_on() {
                device.run_once(&mut |frames, time| writer.write(frames, time))?;
                s.slots[slot].gaps.fetch_add(std::mem::take(&mut device.gaps), Relaxed);
            }
            Ok(())
        })();
        end.send(None);
        r
    });
}

pub fn output_thread(s: &Shared, slot: usize, mut end: SlotEnd<LinkWriter>) {
    keep_running(s, slot, |choice, go_on| {
        let r = (|| {
            let mut device = Output::open(&choice.id, &options(choice))?;
            let rate = f64::from(device.format().rate);
            let (mix_rate, block) = (f64::from(s.rate.load(Relaxed)), f64::from(s.block.load(Relaxed)));
            let delay = block + (device.period() as f64 / rate + LATE_SECONDS) * mix_rate;
            let (writer, mut reader) = link(mix_rate, rate, delay.ceil() as usize);
            let latency = reader.latency() + device.buffer() as f64 / rate;
            running(s, slot, device.format().rate, latency, Some(writer.stats()));
            end.send(Some(writer));
            device.start()?;
            while go_on() {
                device.run_once(&mut |frames, time| reader.read(frames, time))?;
                s.slots[slot]
                    .gaps
                    .fetch_add(std::mem::take(&mut device.position.underruns), Relaxed);
            }
            Ok(())
        })();
        end.send(None);
        r
    });
}

/// Runs the mix on A1's device. While there is none, the internal clock keeps everything else going.
pub fn clock_thread(s: &Shared, mut graph: Graph) {
    let slot = FIRST_BUS;
    let me = &s.slots[slot];
    let _thread = enter(s, slot);
    while !s.stopping() {
        let generation = me.generation.load(Acquire);
        let Some(choice) = lock(&me.choice).clone() else {
            s.set_status(slot, "off");
            run_internal_clock(s, &mut graph, generation, None);
            continue;
        };
        if choice.asio {
            let _ = s.marker.mark(&choice.id);
            let cfg = AsioConfig {
                want_rate: choice.rate.map(f64::from),
                want_frames: choice.frames,
                ..Default::default()
            };
            let clsid = choice.id.clone();
            let open = Box::new(move |r, f| unsafe { open_com(&clsid, std::ptr::null_mut(), r, f) });
            let (returned, outcome) = run_asio_clock(s, graph, generation, open, cfg, Some(&s.asio));
            graph = returned;
            if outcome.clean_stop {
                s.marker.clear();
            }
            if let Err(e) = outcome.result {
                s.set_status(slot, &e);
                run_internal_clock(s, &mut graph, generation, None);
            }
            continue;
        }
        let r = (|| -> windows::core::Result<()> {
            let mut device = Output::open(&choice.id, &options(&choice))?;
            let rate = device.format().rate;
            s.set_clock(&mut graph, rate, device.period(), false);
            running(s, slot, rate, device.buffer() as f64 / f64::from(rate), None);
            device.start()?;
            while !s.stopping() && me.generation.load(Acquire) == generation {
                device.run_once(&mut |frames, time| graph.process(frames, time, f64::from(rate)))?;
                me.gaps
                    .fetch_add(std::mem::take(&mut device.position.underruns), Relaxed);
            }
            Ok(())
        })();
        if let Err(e) = r {
            s.set_status(slot, &format!("waiting for the device: {}", e.message()));
            run_internal_clock(s, &mut graph, generation, Some(RETRY));
        }
    }
}
