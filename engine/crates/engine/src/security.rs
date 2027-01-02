//! Access rules for the pipe and the levels page: only the user who runs the engine.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken};
use windows::core::{HSTRING, PWSTR, Result};

/// The user's SID as text.
fn user_sid() -> Result<String> {
    // SAFETY: the buffer is aligned for TOKEN_USER and as long as Windows asked for; the handle and
    // the text are freed once.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut len = 0;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buffer = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let r = GetTokenInformation(token, TokenUser, Some(buffer.as_mut_ptr().cast()), len, &mut len);
        let _ = CloseHandle(token);
        r?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text)?;
        let s = String::from_utf16_lossy(text.as_wide());
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(s)
    }
}

/// Access rules for CreateNamedPipe and CreateFileMapping.
pub struct Access {
    descriptor: PSECURITY_DESCRIPTOR,
}

impl Access {
    /// `rights` in SDDL form: `GA` = everything, `GR` = read.
    ///
    /// Network logons are refused. The label lets the user's normal programs talk to an engine
    /// that was started as administrator.
    pub fn only_me(rights: &str) -> Result<Self> {
        let sddl = format!("D:P(D;;GA;;;NU)(A;;{rights};;;{})S:(ML;;NW;;;ME)", user_sid()?);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the text lives during the call; the result is freed in Drop.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(sddl),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
        }
        Ok(Self { descriptor })
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: allocated by Windows with LocalAlloc in `only_me`.
        unsafe { LocalFree(Some(HLOCAL(self.descriptor.0))) };
    }
}

/// The Windows session of this process: each signed-in user has another one.
pub fn session() -> u32 {
    let mut id = 0;
    // SAFETY: writes to a local variable.
    let _ = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) };
    id
}
