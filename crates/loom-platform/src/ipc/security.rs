//! Adapted from crates/daemon/src/platform/windows/security.rs.
use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::OpenProcessToken;

pub(super) struct SecurityDescriptor(LocalMemory);

impl SecurityDescriptor {
    pub(super) fn for_user(sid: &str) -> io::Result<Self> {
        let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let mut descriptor = null_mut();
        // SAFETY: sddl is terminated, and the output slot owns a LocalFree allocation on success.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(LocalMemory(descriptor)))
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }
}

pub(super) fn current_user_sid() -> io::Result<String> {
    // SAFETY: pseudo-handle valid for this call.
    process_sid(unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() })
}

pub(super) fn process_sid(process: HANDLE) -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: success supplies an exclusively owned token handle in the output slot.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut len = 0;
    // SAFETY: a null buffer queries the required number of bytes in len.
    if unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut len) }
        == 0
    {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Err(error);
        }
    }
    let mut info = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
    // SAFETY: the allocation is sufficiently sized and aligned for TOKEN_USER and the SID data.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            info.as_mut_ptr().cast(),
            len,
            &mut len,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful TokenUser writes the initialized struct and the SID inside info.
    let user = unsafe { &*info.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}

pub(super) fn verify_owner(pipe: &OwnedHandle, expected_sid: &str) -> io::Result<()> {
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the output slots are writable and the SID refers into the returned allocation.
    let result = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    let _memory = LocalMemory(descriptor);
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    if sid_string(owner)? == expected_sid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "service pipe belongs to a different user",
        ))
    }
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut string = null_mut();
    // SAFETY: caller keeps the source SID alive. Success allocates a null-terminated UTF-16 string.
    if unsafe { ConvertSidToStringSidW(sid, &mut string) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _memory = LocalMemory(string.cast());
    // SAFETY: ConvertSidToStringSidW guarantees the terminator in the returned allocation.
    let len = unsafe { (0..).find(|&len| *string.add(len) == 0).unwrap() };
    // SAFETY: the length lies within the live LocalFree allocation.
    let string = unsafe { std::slice::from_raw_parts(string, len) };
    String::from_utf16(string).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(super) fn wide(string: &str) -> Vec<u16> {
    string.encode_utf16().chain(Some(0)).collect()
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: all non-null pointers in LocalMemory are returned by a LocalFree API.
        if self.0 != null::<c_void>().cast_mut() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}
