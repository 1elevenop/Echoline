//! Windows COM loader, registry enumeration, and single-threaded apartment message pump for ASIO
//! drivers.

use super::session::{AsioError, Session};
use echoline_asio_abi::Asio;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSIDFromString, COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage,
};
use windows::core::{GUID, PCWSTR, w};

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoCreateInstance(
        rclsid: *const GUID,
        p_unk_outer: *mut c_void,
        dw_cls_context: u32,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> i32;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverInfo {
    pub clsid: String,
    pub name: String,
}

/// Initializes single-threaded COM (`COINIT_APARTMENTTHREADED`) on the calling thread until dropped.
///
/// Not `Send`: COM STA must be uninitialized on the same thread that initialized it.
pub struct Sta(());

impl Sta {
    pub fn enter() -> Result<Self, AsioError> {
        // SAFETY: balanced by CoUninitialize in `Drop` on the same thread (`Sta` is `!Send`).
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| AsioError {
                code: None,
                text: format!("COM STA failed: {}", e.message()),
            })?;
        Ok(Self(()))
    }
}

impl Drop for Sta {
    fn drop(&mut self) {
        // SAFETY: see `Sta::enter`.
        unsafe { CoUninitialize() };
    }
}

/// An auto-reset Win32 event paired with the STA thread's message pump.
pub struct StaWake {
    event: HANDLE,
}

// SAFETY: a Win32 event handle can be signaled from any thread (`SetEvent`) and waited on by the
// STA thread.
unsafe impl Send for StaWake {}
unsafe impl Sync for StaWake {}

impl StaWake {
    pub fn new() -> Result<Self, AsioError> {
        // SAFETY: creates an unnamed auto-reset event owned by this struct until `Drop`.
        let event = unsafe { CreateEventW(None, false, false, None) }.map_err(|e| AsioError {
            code: None,
            text: format!("CreateEventW failed: {}", e.message()),
        })?;
        Ok(Self { event })
    }

    pub fn signal(&self) {
        // SAFETY: `self.event` stays valid until `Drop`.
        let _ = unsafe { SetEvent(self.event) };
    }

    /// Dispatches all queued Win32/COM messages, then waits up to `timeout_ms` for either `signal`
    /// or another message.
    pub fn pump_and_wait(&self, timeout_ms: u32) {
        self.pump();
        // SAFETY: `[self.event]` is a valid 1-element handle slice for the duration of the wait.
        let r =
            unsafe { MsgWaitForMultipleObjectsEx(Some(&[self.event]), timeout_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        if r.0 == WAIT_OBJECT_0.0 + 1 {
            self.pump();
        }
    }

    pub fn pump(&self) {
        let mut msg = MSG::default();
        // SAFETY: standard thread message pump on the STA thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

impl Drop for StaWake {
    fn drop(&mut self) {
        // SAFETY: `self.event` came from `CreateEventW`.
        let _ = unsafe { CloseHandle(self.event) };
    }
}

struct RegKey(HKEY);
impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by `RegOpenKeyExW`.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn read_reg_string(key: HKEY, name: PCWSTR) -> Option<String> {
    let mut ty = REG_VALUE_TYPE::default();
    let mut bytes = 0u32;
    // SAFETY: queries required buffer size first, then reads UTF-16 string data.
    unsafe {
        if RegQueryValueExW(key, name, None, Some(&mut ty), None, Some(&mut bytes)).is_err() {
            return None;
        }
        if ty != REG_SZ || bytes < 2 {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        if RegQueryValueExW(
            key,
            name,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&mut bytes),
        )
        .is_err()
        {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

/// Lists all ASIO drivers registered under `HKLM\SOFTWARE\ASIO`.
pub fn list() -> Vec<DriverInfo> {
    let mut root = HKEY::default();
    // SAFETY: opens HKLM\SOFTWARE\ASIO read-only; `RegKey` closes it on drop.
    let err = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\ASIO"), Some(0), KEY_READ, &mut root) };
    if err.is_err() {
        if err != ERROR_FILE_NOT_FOUND {
            return Vec::new();
        }
        return Vec::new();
    }
    let root = RegKey(root);

    let mut out = Vec::new();
    let mut index = 0u32;
    loop {
        let mut name_buf = [0u16; 256];
        let mut len = name_buf.len() as u32;
        // SAFETY: enumerates subkey names into `name_buf`.
        let err = unsafe {
            RegEnumKeyExW(
                root.0,
                index,
                Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        index += 1;
        if err == ERROR_NO_MORE_ITEMS {
            break;
        }
        if err.is_err() {
            continue;
        }
        let key_name = String::from_utf16_lossy(&name_buf[..len as usize]);
        let mut sub = HKEY::default();
        // SAFETY: `name_buf` is nul-terminated by `RegEnumKeyExW`.
        if unsafe { RegOpenKeyExW(root.0, PCWSTR(name_buf.as_ptr()), Some(0), KEY_READ, &mut sub) }.is_err() {
            continue;
        }
        let sub = RegKey(sub);
        let Some(clsid) = read_reg_string(sub.0, w!("CLSID")) else {
            continue;
        };
        if parse_clsid(&clsid).is_err() {
            continue;
        }
        let name = read_reg_string(sub.0, w!("Description"))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(key_name);
        out.push(DriverInfo { clsid, name });
    }
    out
}

fn parse_clsid(clsid: &str) -> Result<GUID, AsioError> {
    let wide: Vec<u16> = clsid.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is nul-terminated UTF-16.
    unsafe { CLSIDFromString(PCWSTR(wide.as_ptr())) }.map_err(|e| AsioError {
        code: None,
        text: format!("Invalid ASIO CLSID '{clsid}': {}", e.message()),
    })
}

/// Instantiates the COM ASIO driver for `clsid` (on an STA thread) and opens a [`Session`].
///
/// # Safety
/// Must run on a thread that entered [`Sta`], and `hwnd` must be null or a valid window handle on
/// this thread.
pub unsafe fn open_com(
    clsid: &str,
    hwnd: *mut c_void,
    want_rate: Option<f64>,
    want_frames: Option<u32>,
) -> Result<Session, AsioError> {
    let guid = parse_clsid(clsid)?;
    let mut raw: *mut c_void = ptr::null_mut();
    // ASIO drivers expose an interface whose IID equals the driver's CLSID.
    // SAFETY: COM STA is active on this thread; on success `raw` holds one owned reference.
    let hr = unsafe { CoCreateInstance(&guid, ptr::null_mut(), CLSCTX_INPROC_SERVER.0, &guid, &mut raw) };
    if hr < 0 {
        return Err(AsioError {
            code: None,
            text: format!("CoCreateInstance({clsid}) failed (HRESULT 0x{:08x})", hr as u32),
        });
    }
    let Some(driver) = NonNull::new(raw.cast::<Asio>()) else {
        return Err(AsioError {
            code: None,
            text: format!("CoCreateInstance({clsid}) returned null."),
        });
    };
    // SAFETY: `driver` is a live COM `Asio` interface created on this thread with refcount 1.
    unsafe { Session::open(driver, hwnd, want_rate, want_frames) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};

    #[test]
    fn sta_and_message_pump_run_and_wake() {
        let _ = list();
        let wake = Arc::new(StaWake::new().unwrap());
        let woken = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let w2 = wake.clone();
        let woken2 = woken.clone();
        let t = std::thread::spawn(move || {
            let _sta = Sta::enter().unwrap();
            let tid = unsafe { GetCurrentThreadId() };
            tx.send(tid).unwrap();
            // Pump until `PostThreadMessageW` arrives, then check `StaWake::signal`.
            w2.pump_and_wait(1000);
            woken2.store(true, SeqCst);
            w2.pump_and_wait(1000);
        });
        let tid = rx.recv().unwrap();
        // Give the STA thread a moment to enter its message queue, then post a message.
        std::thread::sleep(std::time::Duration::from_millis(20));
        unsafe {
            let _ = PostThreadMessageW(tid, WM_APP, Default::default(), Default::default());
        }
        for _ in 0..100 {
            if woken.load(SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(woken.load(SeqCst));
        wake.signal();
        t.join().unwrap();
    }
}
