//! Loads the built DLL without COM registration. Windows CI runs this after building.
#[cfg(not(windows))]
fn main() {}
#[cfg(windows)]
fn main() {
    host::run()
}
#[cfg(windows)]
mod host {
    #![allow(unsafe_op_in_unsafe_fn)]
    use echoline_asio_abi::*;
    use std::{
        ffi::{CString, c_void},
        ptr::null_mut,
        sync::atomic::{AtomicUsize, Ordering::*},
        time::{Duration, Instant},
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(path: *const u16) -> *mut c_void;
        fn GetProcAddress(lib: *mut c_void, name: *const i8) -> *mut c_void;
        fn FreeLibrary(lib: *mut c_void) -> i32;
    }
    #[repr(C)]
    struct Factory {
        query: usize,
        add: usize,
        release: unsafe extern "system" fn(*mut *const Factory) -> u32,
        create: unsafe extern "system" fn(*mut *const Factory, *mut c_void, *const Guid, *mut *mut c_void) -> i32,
        lock: usize,
    }
    static TICKS: AtomicUsize = AtomicUsize::new(0);
    static INPUT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
    static OUTPUT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
    static ECHO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static RESETS: AtomicUsize = AtomicUsize::new(0);
    static BAD: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn switch(half: i32, _: i32) {
        let n = TICKS.load(Relaxed);
        if half as usize != n % 2 {
            BAD.fetch_add(1, Relaxed);
        }
        for i in 0..128 {
            let sample = *(INPUT[half as usize].load(Relaxed) as *const f32).add(i);
            if !ECHO.load(Relaxed) && sample != 0. {
                BAD.fetch_add(1, Relaxed);
            }
            *(OUTPUT[half as usize].load(Relaxed) as *mut f32).add(i) = sample;
        }
        TICKS.fetch_add(1, Release);
    }
    unsafe extern "C" fn change(_: f64) {}
    unsafe extern "C" fn message(selector: i32, _: i32, _: *mut c_void, _: *mut f64) -> i32 {
        if selector == message::RESET_REQUEST {
            RESETS.fetch_add(1, Release);
        }
        0
    }
    unsafe extern "C" fn time(_: *mut Time, i: i32, b: i32) -> *mut Time {
        switch(i, b);
        null_mut()
    }
    pub fn run() {
        let path = std::env::current_exe()
            .unwrap()
            .with_file_name("echoline_asio_driver.dll");
        let wide: Vec<_> = path.to_str().unwrap().encode_utf16().chain([0]).collect();
        unsafe {
            let lib = LoadLibraryW(wide.as_ptr());
            assert!(!lib.is_null(), "{}", std::io::Error::last_os_error());
            let symbol = |s: &str| {
                let p = GetProcAddress(lib, CString::new(s).unwrap().as_ptr());
                assert!(!p.is_null());
                p
            };
            let get: unsafe extern "system" fn(*const Guid, *const Guid, *mut *mut c_void) -> i32 =
                std::mem::transmute(symbol("DllGetClassObject"));
            let unload: unsafe extern "system" fn() -> i32 = std::mem::transmute(symbol("DllCanUnloadNow"));
            let factory_id = Guid(1, 0, 0, [192, 0, 0, 0, 0, 0, 0, 70]);
            let cb = Callbacks {
                buffer_switch: switch,
                sample_rate_did_change: change,
                message,
                buffer_switch_time_info: time,
            };
            use echoline_asio_link::ipc::Port;
            use std::thread;
            if (0..12).any(|i| Port::open(i, None).is_ok()) {
                println!("Close the mixer to run the isolated DLL test host.");
                std::process::exit(2);
            }
            let _directory = Port::test_server(echoline_asio_link::SLOTS).unwrap();
            for run in 0..101 {
                let test_port = if run == 100 {
                    ECHO.store(true, Release);
                    Some(Port::test_server((run as usize % 3) * 4).unwrap())
                } else {
                    None
                };
                let id = Guid(
                    echoline_asio_link::CLASS_PREFIX + run % 3,
                    0x953b,
                    0x4c12,
                    [0xb2, 0x50, 0x38, 0x0f, 0xc4, 0x29, 0xa3, 0x15],
                );
                let mut f = null_mut();
                assert_eq!(get(&id, &factory_id, &mut f), 0);
                let factory = f.cast::<*const Factory>();
                let mut obj = null_mut();
                assert_eq!(((**factory).create)(factory, null_mut(), &id, &mut obj), 0);
                ((**factory).release)(factory);
                let p = obj.cast::<Asio>();
                let v = &*(*p).vtable;
                assert_eq!((v.init)(p, null_mut()), 1);
                let (mut ins, mut outs) = (0, 0);
                assert_eq!((v.get_channels)(p, &mut ins, &mut outs), 0);
                assert_eq!((ins, outs), (8, 8));
                let mut b = [BufferInfo {
                    is_input: 1,
                    channel: 0,
                    buffers: [null_mut(); 2],
                }; 2];
                b[1].is_input = 0;
                assert_eq!((v.create_buffers)(p, b.as_mut_ptr(), 2, 128, &cb), 0);
                for half in 0..2 {
                    INPUT[half].store(b[0].buffers[half] as usize, Relaxed);
                    OUTPUT[half].store(b[1].buffers[half] as usize, Relaxed);
                }
                TICKS.store(0, Relaxed);
                assert_eq!((v.start)(p), 0);
                let start = Instant::now();
                // The callback echoes a binary-exact ramp. Pump a single block at a
                // time and check every sample across the DLL boundary.
                if let Some(ref port) = test_port {
                    let page = port.data();
                    for tick in 0..32 {
                        let ramp: [[f32; 8]; 128] = std::array::from_fn(|i| [(tick * 128 + i + 1) as f32 / 8192.; 8]);
                        assert_eq!(page.to_daw.write(&ramp), 128);
                        page.engine_seq.fetch_add(1, Release);
                        port.wake();
                        while page.from_daw.available() < 128 {
                            assert!(start.elapsed() < Duration::from_secs(3));
                            thread::yield_now();
                        }
                        let mut result = [[0.; 8]; 128];
                        assert_eq!(page.from_daw.read(&mut result), 128);
                        for (actual, sent) in result.iter().zip(ramp) {
                            assert_eq!(actual[0], sent[0]);
                        }
                    }
                }
                while TICKS.load(Acquire) < 3 {
                    assert!(start.elapsed() < Duration::from_secs(2));
                    std::thread::sleep(Duration::from_millis(1));
                }
                if let Some(ref port) = test_port {
                    // Refuse a rate reset. The driver must keep switching silent buffers.
                    let shared = port.data();
                    shared.rate.store(96000, Release);
                    shared.generation.fetch_add(1, Release);
                    port.wake();
                    let timeout = Instant::now() + Duration::from_secs(2);
                    while RESETS.load(Acquire) == 0 || TICKS.load(Acquire) < 35 {
                        assert!(Instant::now() < timeout, "driver stopped after declined reset");
                        thread::sleep(Duration::from_millis(1));
                    }
                    assert_eq!(RESETS.load(Relaxed), 1);
                }
                assert_eq!((v.stop)(p), 0);
                assert_eq!((v.dispose_buffers)(p), 0);
                assert_eq!((v.release)(p), 0);
                assert_eq!(unload(), 0);
            }
            assert_eq!(BAD.load(Relaxed), 0);
            assert_ne!(FreeLibrary(lib), 0);
        }
        println!("100 driver lifecycles and 4096 sample-exact loopback frames passed");
    }
}
