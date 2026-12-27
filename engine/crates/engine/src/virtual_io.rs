//! The only OS call on the clock path is a nonblocking event signal per ready client
//! after the complete device block. All handles, links and scratch are prepared before start.
use crate::security::Access;
use echoline_asio_link::{EngineLink, SLOTS, ipc::Port, slot_state};
use echoline_dsp::Frame;
use std::sync::{Arc, atomic::Ordering::*};

pub type Ports = Arc<Vec<Port>>;
pub struct Virtual {
    _directory: Option<Port>,
    ports: Ports,
    links: [EngineLink; SLOTS],
    ready: [bool; SLOTS],
    scratch: Vec<Frame>,
    block: usize,
}
impl Virtual {
    pub fn new() -> windows::core::Result<Self> {
        // Only a brief directory lookup can overlap a restart. DAWs keep
        // their audio rings under the old generation's names.
        // Allow an immediate mixer restart while the DAW is still open.
        let result = Self::open(0);
        if !cfg!(test)
            && result
                .as_ref()
                .is_err_and(|e| e.code() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS.to_hresult())
        {
            std::thread::sleep(std::time::Duration::from_millis(650));
            return Self::open(0);
        }
        result
    }
    fn open(base: usize) -> windows::core::Result<Self> {
        let access = Access::only_me("GA")?;
        let attributes = access.attributes();
        let directory = if base == 0 {
            let p = Port::open(SLOTS, Some(&attributes))?;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64;
            p.data()
                .engine_seq
                .store(stamp ^ u64::from(std::process::id()), Release);
            Some(p)
        } else {
            None
        };
        let ports = (0..SLOTS)
            .map(|i| Port::open(base + i, Some(&attributes)))
            .collect::<windows::core::Result<Vec<_>>>()?;
        Ok(Self {
            _directory: directory,
            ports: Arc::new(ports),
            links: std::array::from_fn(|_| EngineLink::new()),
            ready: [false; SLOTS],
            scratch: vec![[0.; 8]; 512],
            block: 0,
        })
    }
    pub fn ports(&self) -> Ports {
        self.ports.clone()
    }
    pub fn configure(&mut self, frames: usize, rate: u32) {
        self.block = 0;
        self.begin(frames, rate);
    }
    pub fn begin(&mut self, frames: usize, rate: u32) {
        // Varying packet lengths are normal for shared WASAPI. Only a new
        // negotiated clock can shrink the advertised maximum.
        let frames = frames.max(self.block);
        self.block = frames.clamp(1, 4096);
        self.ready.fill(false);
        for (i, p) in self.ports.iter().enumerate() {
            let s = p.data();
            if s.rate.load(Relaxed) != rate || s.engine_block.load(Relaxed) != self.block as u32 {
                s.rate.store(rate, Relaxed);
                s.engine_block.store(self.block as u32, Relaxed);
                s.generation.fetch_add(1, Release);
                self.links[i].reset();
                s.from_daw.skip(s.from_daw.available());
            }
        }
    }
    pub fn receive(&mut self, strips: &mut [Vec<Frame>], n: usize) {
        for (i, p) in self.ports.iter().enumerate() {
            let s = p.data();
            let tmp = &mut self.scratch[..n];
            if self.links[i].read_from_daw(s, tmp, self.block) {
                for (dst, src) in strips[5 + i / 4][..n].iter_mut().zip(tmp) {
                    for (x, y) in dst.iter_mut().zip(src) {
                        *x += *y;
                    }
                }
            }
        }
    }
    pub fn send(&mut self, buses: &[Vec<Frame>], n: usize) {
        for (i, p) in self.ports.iter().enumerate() {
            self.ready[i] |= self.links[i].write_to_daw(p.data(), &buses[5 + i / 4][..n]);
        }
    }
    pub fn finish(&self) {
        for (p, ready) in self.ports.iter().zip(self.ready) {
            if ready {
                p.wake();
            }
        }
    }
}

// Poll on the housekeeping thread. Reclamation and ring reset happen only in the graph.
pub fn reap(ports: &Ports, previous: &mut [(u64, u32); SLOTS]) {
    for (p, (last, misses)) in ports.iter().zip(previous) {
        let s = p.data();
        let state = s.state.load(Acquire);
        let seq = s.client_seq.load(Acquire);
        if matches!(state, slot_state::ACTIVE | slot_state::CLAIMED) && seq == *last {
            *misses += 1;
            if *misses >= 150 {
                let _ = s.state.compare_exchange(state, slot_state::RECLAIM, AcqRel, Relaxed);
                *misses = 0;
            }
        } else {
            *misses = 0;
        }
        *last = seq;
    }
}

pub fn status(ports: &Ports) -> serde_json::Value {
    serde_json::Value::Array(
        ports
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let s = p.data();
                (s.state.load(Acquire) == slot_state::ACTIVE).then(|| {
                    serde_json::json!({
                        "device":i/4+1,"pid":s.client_pid.load(Relaxed),"frames":s.daw_block.load(Relaxed),
                        "delay":s.delay_frames.load(Relaxed),"late":s.late_blocks.load(Relaxed)
                    })
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoline_asio_link::ipc::Client;

    #[test]
    fn twelve_clients_route_coded_frames_reject_a_fifth_and_recover() {
        // A separate namespace allows the developer's mixer to run during this test.
        let base = std::process::id() as usize + 1000;
        let mut graph = Virtual::open(base * 4).unwrap();
        let ports = graph.ports();
        let mut clients = Vec::new();
        for d in 0..3 {
            for _ in 0..4 {
                clients.push(Client::claim(base + d, 128).unwrap());
            }
            assert!(Client::claim(base + d, 128).is_none());
        }
        assert_eq!(status(&ports).as_array().unwrap().len(), 12);
        let mut strips = vec![vec![[0.; 8]; 128]; 8];
        let mut buses = strips.clone();
        let mut incoming = [[0.; 8]; 128];

        let mut first = None;
        let mut delay = None;
        for tick in 0..32 {
            for i in 0..128 {
                for d in 0..3 {
                    buses[5 + d][i] =
                        std::array::from_fn(|c| (1 + 128 * tick + i + 10000 * d + 1000 * c) as f32 / 65536.);
                }
            }
            strips.iter_mut().for_each(|x| x.fill([0.; 8]));
            graph.begin(128, 48000);
            graph.receive(&mut strips, 128);
            graph.send(&buses, 128);
            graph.finish();
            for (idx, c) in clients.iter().enumerate() {
                assert!(c.0.wait(50));
                let s = c.0.data();
                assert_eq!(s.to_daw.read(&mut incoming), 128);
                assert_eq!(incoming[..], buses[5 + idx / 4]);
                assert_eq!(s.from_daw.write(&incoming), 128);
                s.client_seq.fetch_add(1, Release);
                assert_eq!(s.late_blocks.load(Relaxed), 0);
            }
            if strips[5][0][0] > 0. {
                let frames = tick * 128;
                let latency = *delay.get_or_insert(frames);
                let sent = frames - latency;
                first.get_or_insert(tick);
                for d in 0..3 {
                    for i in 0..128 {
                        for ch in 0..8 {
                            assert_eq!(
                                strips[d + 5][i][ch],
                                4. * (sent + 1 + i + 10000 * d + 1000 * ch) as f32 / 65536.
                            );
                        }
                    }
                }
            }
        }
        assert!(first.is_some());
        assert_eq!(
            ports[0].data().delay_frames.load(Relaxed) as usize,
            first.unwrap() * 128
        );
        let s = ports[0].data();
        let epoch = s.generation.load(Acquire);
        graph.begin(2560, 96000);
        assert!(s.generation.load(Acquire) > epoch);
        assert_eq!(s.rate.load(Acquire), 96000);
        assert_eq!(s.engine_block.load(Acquire), 2560);
        let mut previous = [(0, 0); SLOTS];
        for _ in 0..160 {
            reap(&ports, &mut previous);
        }
        graph.receive(&mut strips, 128);
        assert_eq!(s.state.load(Acquire), slot_state::FREE);
        let stale = clients.remove(0);
        drop(clients);
        let next = Client::claim(base, 128).unwrap();
        drop(stale);
        assert_eq!(next.0.data().state.load(Acquire), slot_state::ACTIVE);
        assert_eq!(next.0.data().to_daw.available(), 0);
        assert_eq!(next.0.data().from_daw.available(), 0);
    }
}
