//! The command pipe and the levels page.

use crate::core::Engine;
use crate::levels;
use crate::requests::{MAX_LINE, answer};
use crate::security::{Access, session};
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Memory::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{HSTRING, PCWSTR, Result};

/// Programs that can be connected at the same time.
const CONNECTIONS: usize = 8;
/// A request that has begun must be complete after this time, and an answer must be read.
const TIMEOUT: Duration = Duration::from_secs(10);

pub fn pipe_name(suffix: &str) -> String {
    format!(r"\\.\pipe\EcholineEngine-{}{suffix}", session())
}

pub fn levels_name(suffix: &str) -> String {
    format!(r"Local\EcholineEngineLevels{suffix}")
}

struct Handle(HANDLE);
// SAFETY: a pipe or event handle can be used from any thread; each one has a single user here.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// One end of the pipe. It keeps its handle between clients, so the name is never free for
/// another program to take.
struct Connection {
    pipe: Handle,
    event: Handle,
}

/// All connections. Creating them fails when an engine already runs in this session.
pub struct Server(Vec<Connection>);

impl Server {
    pub fn new(name: &str) -> Result<Self> {
        let access = Access::only_me("GA")?;
        let attributes = access.attributes();
        let name = HSTRING::from(name);
        let make = |i: usize| {
            let first = if i == 0 {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                Default::default()
            };
            // SAFETY: the name and the attributes live during the calls.
            unsafe {
                let h = CreateNamedPipeW(
                    &name,
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    CONNECTIONS as u32,
                    MAX_LINE as u32,
                    MAX_LINE as u32,
                    0,
                    Some(&attributes),
                );
                if h == INVALID_HANDLE_VALUE {
                    return Err(windows::core::Error::from_thread());
                }
                let pipe = Handle(h);
                Ok(Connection {
                    pipe,
                    event: Handle(CreateEventW(None, true, false, PCWSTR::null())?),
                })
            }
        };
        Ok(Self((0..CONNECTIONS).map(make).collect::<Result<_>>()?))
    }

    /// Answers requests until the engine stops.
    pub fn run(self, engine: &Engine) {
        std::thread::scope(|s| {
            for c in self.0 {
                s.spawn(move || {
                    while !engine.shared().stopping() {
                        c.serve(engine);
                        // SAFETY: our own pipe.
                        let _ = unsafe { DisconnectNamedPipe(c.pipe.0) };
                    }
                });
            }
        });
    }
}

enum Wait {
    /// Bytes moved; 0 = the client is gone.
    Done(usize),
    TimedOut,
}

impl Connection {
    /// Starts an overlapped call and waits for it, at most until `end`, or until the engine stops.
    fn wait(&self, engine: &Engine, end: Option<Instant>, start: impl FnOnce(*mut OVERLAPPED) -> Result<()>) -> Wait {
        let mut o = OVERLAPPED {
            hEvent: self.event.0,
            ..Default::default()
        };
        let mut n = 0;
        // SAFETY: `o` and the caller's buffer stay in place until the call is complete: every way
        // out goes through GetOverlappedResult with bWait, after a cancel if needed.
        unsafe {
            if let Err(e) = start(&mut o) {
                if e.code() == ERROR_PIPE_CONNECTED.to_hresult() {
                    return Wait::Done(0);
                }
                if e.code() != ERROR_IO_PENDING.to_hresult() {
                    return Wait::Done(0);
                }
            }
            let mut timed_out = false;
            while WaitForSingleObject(self.event.0, 200) != WAIT_OBJECT_0 {
                if engine.shared().stopping() || end.is_some_and(|t| Instant::now() > t) {
                    timed_out = true;
                    let _ = CancelIoEx(self.pipe.0, Some(&o));
                    break;
                }
            }
            match GetOverlappedResult(self.pipe.0, &o, &mut n, true) {
                Ok(()) => Wait::Done(n as usize),
                Err(_) if timed_out => Wait::TimedOut,
                Err(_) => Wait::Done(0),
            }
        }
    }

    fn write(&self, engine: &Engine, text: &str) -> bool {
        let bytes = format!("{text}\n").into_bytes();
        let end = Some(Instant::now() + TIMEOUT);
        let mut at = 0;
        while at < bytes.len() {
            // SAFETY: see `wait`.
            match self.wait(engine, end, |o| unsafe {
                WriteFile(self.pipe.0, Some(&bytes[at..]), None, Some(o))
            }) {
                Wait::Done(n) if n > 0 => at += n,
                _ => return false,
            }
        }
        true
    }

    /// One client: any number of requests, one per line.
    fn serve(&self, engine: &Engine) {
        // SAFETY: see `wait`.
        if let Wait::TimedOut = self.wait(engine, None, |o| unsafe { ConnectNamedPipe(self.pipe.0, Some(o)) }) {
            return;
        }
        let mut line: Vec<u8> = Vec::new();
        let mut piece = vec![0u8; 4096];
        let mut end = None;
        loop {
            while let Some(k) = line.iter().position(|&b| b == b'\n') {
                let rest = line.split_off(k + 1);
                let request = std::mem::replace(&mut line, rest);
                let request = String::from_utf8_lossy(&request);
                if !self.write(engine, &answer(engine, request.trim())) {
                    return;
                }
                end = None;
                // A client that never stops asking must not keep a stopping engine alive.
                if engine.shared().stopping() {
                    self.drain(engine);
                    return;
                }
            }
            if line.len() > MAX_LINE {
                self.write(engine, r#"{"ok":false,"error":"The request is too long."}"#);
                self.drain(engine);
                return;
            }
            if !line.is_empty() && end.is_none() {
                end = Some(Instant::now() + TIMEOUT);
            }
            // SAFETY: see `wait`.
            let r = self.wait(engine, end, |o| unsafe {
                ReadFile(self.pipe.0, Some(&mut piece), None, Some(o))
            });
            match r {
                Wait::Done(n) if n > 0 => line.extend(&piece[..n]),
                _ => return,
            }
        }
    }

    /// Disconnecting throws away what the client has not read yet, so let it read first: until it
    /// hangs up, or for a short time.
    fn drain(&self, engine: &Engine) {
        let end = Instant::now() + Duration::from_secs(2);
        let mut piece = vec![0u8; 4096];
        while Instant::now() < end {
            // SAFETY: see `wait`.
            let r = self.wait(engine, Some(end), |o| unsafe {
                ReadFile(self.pipe.0, Some(&mut piece), None, Some(o))
            });
            if !matches!(r, Wait::Done(n) if n > 0) {
                return;
            }
        }
    }
}

/// Sends one request to a running engine and returns its answer.
pub fn ask(name: &str, request: &str) -> io::Result<String> {
    let end = Instant::now() + Duration::from_secs(5);
    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(name) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(50));
            }
            r => break r?,
        }
    };
    pipe.write_all(format!("{}\n", request.replace(['\r', '\n'], " ")).as_bytes())?;
    let mut line = String::new();
    BufReader::new(pipe).read_line(&mut line)?;
    if line.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the engine closed the connection",
        ));
    }
    Ok(line.trim_end().to_string())
}

/// The shared memory with the levels. Other programs of this user can only read it.
pub struct LevelsMemory {
    _file: Handle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl LevelsMemory {
    pub fn new(name: &str) -> Result<Self> {
        let access = Access::only_me("GR")?;
        let attributes = access.attributes();
        // SAFETY: the name and attributes live during the call; the view is unmapped in Drop.
        unsafe {
            let h = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(&attributes),
                PAGE_READWRITE,
                0,
                levels::SIZE as u32,
                &HSTRING::from(name),
            )?;
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            let file = Handle(h);
            if existed {
                return Err(ERROR_ALREADY_EXISTS.into());
            }
            let view = MapViewOfFile(file.0, FILE_MAP_WRITE, 0, 0, levels::SIZE);
            if view.Value.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            Ok(Self { _file: file, view })
        }
    }

    pub fn words(&self) -> &[AtomicU32] {
        // SAFETY: the view is SIZE bytes long, page-aligned, and lives as long as `self`. All
        // access goes through atomics.
        unsafe { std::slice::from_raw_parts(self.view.Value.cast(), levels::SIZE / 4) }
    }
}

impl Drop for LevelsMemory {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`.
        let _ = unsafe { UnmapViewOfFile(self.view) };
    }
}
