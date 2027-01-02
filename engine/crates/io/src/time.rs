//! The one time base of the engine, in seconds: QPC on Windows, as the audio devices report it.

#[cfg(windows)]
pub fn now() -> f64 {
    use std::sync::OnceLock;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    static FREQUENCY: OnceLock<f64> = OnceLock::new();
    let mut t = 0i64;
    // SAFETY: both calls only write to the given variable. They cannot fail since Windows XP.
    let per_second = *FREQUENCY.get_or_init(|| {
        let mut f = 1i64;
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f as f64
    });
    let _ = unsafe { QueryPerformanceCounter(&mut t) };
    t as f64 / per_second
}

#[cfg(not(windows))]
pub fn now() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Makes this thread treat very small numbers as zero. Filters that fade out would otherwise
/// become many times slower. Call it once on every audio thread.
pub fn flush_denormals() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: only sets the flush-to-zero and denormals-are-zero bits of this thread's SSE control
    // register; the memory is a local variable of the right size.
    unsafe {
        let mut csr = 0u32;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut csr, options(nostack));
        csr |= 0x8040;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &csr, options(nostack, readonly));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn denormals_become_zero() {
        std::thread::spawn(|| {
            super::flush_denormals();
            assert_eq!(std::hint::black_box(1e-38f32) * std::hint::black_box(0.01), 0.0);
        })
        .join()
        .unwrap();
        assert!(super::now() <= super::now());
    }
}
