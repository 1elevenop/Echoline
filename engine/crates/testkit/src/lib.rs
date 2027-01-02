//! Test signals, measurements and the no-allocation check. Only tests and benchmarks use this crate.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f64::consts::TAU;

/// One moment of audio, 8 channels (the same layout as `echoline_dsp::Frame`).
pub type Frame = [f32; 8];

// ---------------------------------------------------------------- no-allocation check

thread_local! {
    static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
    static VIOLATIONS: Cell<usize> = const { Cell::new(0) };
}

/// Counts every allocation and release made inside [`no_alloc`]. A test file turns it on with
/// `#[global_allocator] static A: CheckedAlloc = CheckedAlloc;`
pub struct CheckedAlloc;

fn note() {
    // try_with: a thread that is ending may still free memory after its thread-locals are gone.
    if FORBIDDEN.try_with(Cell::get).unwrap_or(false) {
        VIOLATIONS.with(|v| v.set(v.get() + 1));
    }
}

// SAFETY: every call goes unchanged to the system allocator; `note` itself never allocates.
unsafe impl GlobalAlloc for CheckedAlloc {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note();
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        note();
        unsafe { System.realloc(p, l, n) }
    }
}

/// Runs `f` and panics if it allocated or freed memory on this thread.
pub fn no_alloc<T>(f: impl FnOnce() -> T) -> T {
    VIOLATIONS.with(|v| v.set(0));
    FORBIDDEN.with(|x| x.set(true));
    let r = f();
    FORBIDDEN.with(|x| x.set(false));
    let n = VIOLATIONS.with(Cell::get);
    assert_eq!(n, 0, "the audio path allocated or freed memory {n} times");
    r
}

// ---------------------------------------------------------------- signals

pub fn sine(freq: f64, amp: f64, rate: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| (amp * (TAU * freq * n as f64 / rate).sin()) as f32)
        .collect()
}

/// White noise between -amp and amp; the same seed gives the same noise.
pub fn noise(seed: u64, amp: f32, frames: usize) -> Vec<f32> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..frames)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            amp * ((x >> 40) as f32 / (1u64 << 23) as f32 - 1.0)
        })
        .collect()
}

/// Puts a mono signal on the given channels; the others are silent.
pub fn on_channels(mono: &[f32], channels: &[usize]) -> Vec<Frame> {
    mono.iter()
        .map(|&x| {
            let mut f = [0.0; 8];
            for &c in channels {
                f[c] = x;
            }
            f
        })
        .collect()
}

pub fn channel(frames: &[Frame], c: usize) -> Vec<f32> {
    frames.iter().map(|f| f[c]).collect()
}

// ---------------------------------------------------------------- measurements

pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

pub fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

/// Amplitude of one frequency (Hann window), exact to about 0.01 dB over many periods.
pub fn tone(x: &[f32], freq: f64, rate: f64) -> f64 {
    let n = x.len() as f64;
    let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (TAU * i as f64 / n).cos();
        let p = TAU * freq * i as f64 / rate;
        re += w * f64::from(v) * p.cos();
        im += w * f64::from(v) * p.sin();
        sum += w;
    }
    2.0 * (re * re + im * im).sqrt() / sum
}

/// Everything in `x` except the sine at `freq`, as an RMS value. Shows distortion, clicks and noise.
pub fn residual(x: &[f32], freq: f64, rate: f64) -> f64 {
    // Least-squares fit of a*cos + b*sin + c.
    let (mut m, mut r) = ([[0.0f64; 3]; 3], [0.0f64; 3]);
    let basis = |i: usize| {
        let p = TAU * freq * i as f64 / rate;
        [p.cos(), p.sin(), 1.0]
    };
    for (i, &v) in x.iter().enumerate() {
        let b = basis(i);
        for j in 0..3 {
            r[j] += b[j] * f64::from(v);
            for k in 0..3 {
                m[j][k] += b[j] * b[k];
            }
        }
    }
    for j in 0..3 {
        for k in j + 1..3 {
            let f = m[k][j] / m[j][j];
            for l in j..3 {
                m[k][l] -= f * m[j][l];
            }
            r[k] -= f * r[j];
        }
    }
    let mut c = [0.0f64; 3];
    for j in (0..3).rev() {
        c[j] = (r[j] - (j + 1..3).map(|k| m[j][k] * c[k]).sum::<f64>()) / m[j][j];
    }
    let s: f64 = x
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let b = basis(i);
            let e = f64::from(v) - (c[0] * b[0] + c[1] * b[1] + c[2] * b[2]);
            e * e
        })
        .sum();
    (s / x.len() as f64).sqrt()
}

/// The largest jump between neighbouring samples; a click shows up as a jump far above the signal's own.
pub fn max_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[global_allocator]
    static A: CheckedAlloc = CheckedAlloc;

    #[test]
    fn measures_known_signals() {
        let x = sine(997.0, 0.5, 48000.0, 48000);
        assert!((tone(&x, 997.0, 48000.0) - 0.5).abs() < 1e-4);
        assert!((rms(&x) - 0.5 / 2f64.sqrt()).abs() < 1e-4);
        assert!(residual(&x, 997.0, 48000.0) < 1e-6);
        let mut y = x.clone();
        y[20000] += 0.1;
        assert!(residual(&y, 997.0, 48000.0) > 1e-4);
        assert!(peak(&noise(1, 0.25, 10000)) <= 0.25);
    }

    #[test]
    fn no_alloc_allows_plain_work() {
        assert_eq!(no_alloc(|| 2 + 2), 4);
    }

    #[test]
    #[should_panic(expected = "allocated")]
    fn no_alloc_catches_an_allocation() {
        no_alloc(|| std::hint::black_box(vec![1u8; 100]));
    }
}
