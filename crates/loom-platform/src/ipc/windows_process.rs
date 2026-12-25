use super::super::{ProcessIdentity, security};
use std::{
    io,
    os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{FILETIME, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        JobObjects::{CreateJobObjectW, IsProcessInJob},
        Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
};

pub(crate) struct Process {
    handle: OwnedHandle,
    pid: u32,
}

impl Process {
    pub(crate) fn open(pid: u32) -> io::Result<Self> {
        Self::with_rights(pid, 0)
    }

    fn with_rights(pid: u32, extra: u32) -> io::Result<Self> {
        // SAFETY: request both liveness and Job query access. OpenProcess
        // returns an owned non-inheritable handle on success.
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | extra,
                0,
                pid,
            )
        };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if security::process_sid(raw)? != security::current_user_sid()? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self { handle, pid })
    }

    pub(super) fn matches_image(&self, install: &std::path::Path, names: &[&str]) -> bool {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        use windows_sys::Win32::System::Threading::{
            PROCESS_NAME_WIN32, QueryFullProcessImageNameW,
        };
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        // SAFETY: the process handle and writable path buffer are live.
        if unsafe {
            QueryFullProcessImageNameW(
                self.handle.as_raw_handle(),
                PROCESS_NAME_WIN32,
                path.as_mut_ptr(),
                &mut len,
            )
        } == 0
        {
            return false;
        }
        let Ok(actual) = std::fs::canonicalize(OsString::from_wide(&path[..len as usize])) else {
            return false;
        };
        names.iter().any(|name| {
            install
                .join(name)
                .canonicalize()
                .is_ok_and(|expected| actual == expected)
        }) && self.identity().is_ok()
    }

    pub(crate) fn identity(&self) -> io::Result<ProcessIdentity> {
        let [mut birth, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        let handle = self.handle.as_raw_handle();
        // SAFETY: the owned handle and all output slots outlive the calls.
        unsafe {
            if GetProcessTimes(handle, &mut birth, &mut exit, &mut kernel, &mut user) == 0 {
                return Err(io::Error::last_os_error());
            }
            if WaitForSingleObject(handle, 0) != WAIT_TIMEOUT {
                return Err(io::ErrorKind::NotFound.into());
            }
        }
        Ok(ProcessIdentity {
            pid: self.pid,
            started: (u64::from(birth.dwHighDateTime) << 32) | u64::from(birth.dwLowDateTime),
        })
    }
}

impl super::super::Peer {
    /// Only Handoff admission may duplicate from this authenticated relay.
    /// Pin the original pipe client's process across the rights upgrade.
    pub fn relay_process(&self) -> io::Result<OwnedHandle> {
        use windows_sys::Win32::System::Threading::PROCESS_DUP_HANDLE;
        let exe = std::env::current_exe()?;
        let install = exe.parent().ok_or(io::ErrorKind::PermissionDenied)?;
        if !self
            .process
            .matches_image(install, &["loomterm-handoff.exe"])
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let relay = Process::with_rights(self.identity.pid, PROCESS_DUP_HANDLE)?;
        if relay.identity()? != self.identity || self.process.identity()? != self.identity {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(relay.handle)
    }
}

pub(crate) fn identify(pid: u32) -> io::Result<ProcessIdentity> {
    Process::open(pid)?.identity()
}

pub(crate) fn parent(pid: u32) -> io::Result<u32> {
    // SAFETY: the process snapshot remains valid during enumeration.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let _owned = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 {
            if entry.th32ProcessID == pid {
                return Ok(entry.th32ParentProcessID);
            }
            ok = Process32NextW(snapshot, &mut entry);
        }
        Err(io::ErrorKind::NotFound.into())
    }
}

/// Per-Terminal membership. Keep alive with the Terminal, and supply this
/// handle to PROC_THREAD_ATTRIBUTE_JOB_LIST at creation, never after spawn.
pub struct Origin(OwnedHandle);

impl Origin {
    pub fn new() -> io::Result<Self> {
        // SAFETY: default unnamed Job permits neither breakaway nor
        // kill-on-close. Its sole owning handle cannot be inherited.
        let raw = unsafe { CreateJobObjectW(null(), null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(raw) }))
    }

    pub fn job_handle(&self) -> BorrowedHandle<'_> {
        self.0.as_handle()
    }

    pub(crate) fn contains(&self, process: &Process) -> io::Result<bool> {
        let mut member = 0;
        // SAFETY: the borrowed Job and process remain open during the query.
        if unsafe {
            IsProcessInJob(
                process.handle.as_raw_handle(),
                self.0.as_raw_handle(),
                &mut member,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(member != 0)
    }
}
