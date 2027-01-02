//! One page-file mapping and one auto-reset event per DAW. Only the engine creates them.
use super::*;
use std::ptr::NonNull;
use windows::Win32::Foundation::*;
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Result};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub struct Port {
    _file: Handle,
    event: Handle,
    view: NonNull<ClientShm>,
}

// Handles are process-wide. All mapped fields are atomic, including the sample bits.
// The last Arc releases the mapping after both the graph and the status reader finish.
unsafe impl Send for Port {}
unsafe impl Sync for Port {}

impl Drop for Port {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view.as_ptr().cast(),
            });
        }
    }
}

impl Port {
    /// For the standalone DLL test host only. Use the token's default DACL.
    pub fn test_server(index: usize) -> Result<Self> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        Self::open(index, Some(&sa))
    }
    pub fn open(index: usize, create: Option<&SECURITY_ATTRIBUTES>) -> Result<Self> {
        // Clients open the directory briefly, then keep only their generation's
        // ring. A suspended host cannot keep the next mixer's slots occupied.
        let generation = if index < SLOTS {
            Self::open(SLOTS, None)?.data().engine_seq.load(Acquire)
        } else {
            0
        };
        let name = format!(r"Local\Echoline.Virtual.{}.{}", SHM_VERSION, index);
        let name = format!("{name}.{generation}");
        let page = HSTRING::from(name.as_str());
        let signal = HSTRING::from(format!("{name}.ready"));
        let size = size_of::<ClientShm>();
        // The new page is system-zeroed. A stale view held by a DAW is rejected until
        // its heartbeat expires and it disconnects. Never reinitialize a live ring.
        unsafe {
            let (file, event) = if let Some(sa) = create {
                let file = Handle(CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    Some(sa),
                    PAGE_READWRITE,
                    0,
                    size as u32,
                    &page,
                )?);
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    return Err(ERROR_ALREADY_EXISTS.into());
                }
                (file, Handle(CreateEventW(Some(sa), false, false, &signal)?))
            } else {
                (
                    Handle(OpenFileMappingW(FILE_MAP_WRITE.0, false, &page)?),
                    Handle(OpenEventW(SYNCHRONIZATION_ACCESS_RIGHTS(0x00100000), false, &signal)?),
                )
            };
            let view = MapViewOfFile(file.0, FILE_MAP_WRITE, 0, 0, size);
            let view = NonNull::new(view.Value.cast::<ClientShm>()).ok_or_else(windows::core::Error::from_thread)?;
            let port = Self {
                _file: file,
                event,
                view,
            };
            let s = port.data();
            if create.is_some() {
                s.rate.store(48000, Relaxed);
                s.engine_block.store(480, Relaxed);
                s.version.store(SHM_VERSION, Relaxed);
                s.magic.store(SHM_MAGIC, Release);
            } else if s.magic.load(Acquire) != SHM_MAGIC || s.version.load(Relaxed) != SHM_VERSION {
                return Err(ERROR_INVALID_DATA.into());
            }
            Ok(port)
        }
    }
    pub fn data(&self) -> &ClientShm {
        unsafe { self.view.as_ref() }
    }
    pub fn wake(&self) {
        unsafe {
            let _ = SetEvent(self.event.0);
        }
    }
    pub fn wait(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.event.0, ms) == WAIT_OBJECT_0 }
    }
}

pub struct Client(pub Port, u64);
impl Client {
    pub fn owns_slot(&self) -> bool {
        self.0.data().lease.load(Acquire) == self.1
    }
    pub fn claim(device: usize, frames: usize) -> Option<Self> {
        (device * 4..device * 4 + 4).find_map(|i| Self::claim_slot(i, frames))
    }
    /// Claims one specific shared-memory slot (used by the insert device's lanes).
    pub fn claim_slot(index: usize, frames: usize) -> Option<Self> {
        let port = Port::open(index, None).ok()?;
        let s = port.data();
        if s.state
            .compare_exchange(slot_state::FREE, slot_state::CLAIMED, Acquire, Relaxed)
            .is_err()
        {
            return None;
        }
        let lease = s.lease.load(Acquire);
        s.client_pid.store(std::process::id(), Relaxed);
        s.daw_block.store(frames as u32, Relaxed);
        if s.state
            .compare_exchange(slot_state::CLAIMED, slot_state::ACTIVE, Release, Relaxed)
            .is_err()
        {
            return None;
        }
        Some(Self(port, lease))
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        if !self.owns_slot() {
            return;
        }
        let _ = self
            .0
            .data()
            .state
            .compare_exchange(slot_state::ACTIVE, slot_state::RECLAIM, Release, Relaxed);
    }
}
