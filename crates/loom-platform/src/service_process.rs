//! Adapted from daemon/src/platform/windows/process.rs. The long-lived service must not retain CLI output pipes.
use std::{
    ffi::OsStr,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::ExitStatusExt,
    },
    process::ExitStatus,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
    },
};

pub struct ServiceProcess(OwnedHandle);

impl ServiceProcess {
    pub fn spawn<'a>(
        program: &OsStr,
        args: impl Iterator<Item = &'a OsStr>,
        flags: u32,
    ) -> io::Result<Self> {
        let application: Vec<_> = program.encode_wide().chain([0]).collect();
        let mut arguments = Vec::new();
        quote(&mut arguments, program)?;
        for argument in args {
            arguments.push(b' ' as u16);
            quote(&mut arguments, argument)?;
        }
        arguments.push(0);
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut child = PROCESS_INFORMATION::default();
        // SAFETY: the wide strings are terminated, the command line is writable, and both
        // structures remain live across creation. The child inherits no caller handles.
        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                arguments.as_mut_ptr(),
                null(),
                null(),
                0,
                flags,
                null_mut(),
                null(),
                &startup,
                &mut child,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful CreateProcessW returns two separately owned handles.
        unsafe {
            drop(OwnedHandle::from_raw_handle(child.hThread));
            Ok(Self(OwnedHandle::from_raw_handle(child.hProcess)))
        }
    }

    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        // SAFETY: the process handle remains live while waiting and querying its exit code.
        match unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(ExitStatus::from_raw(code)))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }
}

fn quote(line: &mut Vec<u16>, argument: &OsStr) -> io::Result<()> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    line.push(QUOTE);
    let mut slashes = 0;
    for unit in argument.encode_wide() {
        match unit {
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "NUL in Service argument",
                ));
            }
            SLASH => slashes += 1,
            _ => {
                // Backslashes immediately before a quote need doubling.
                line.extend(std::iter::repeat_n(
                    SLASH,
                    if unit == QUOTE {
                        2 * slashes + 1
                    } else {
                        slashes
                    },
                ));
                line.push(unit);
                slashes = 0;
            }
        }
    }
    line.extend(std::iter::repeat_n(SLASH, 2 * slashes));
    line.push(QUOTE);
    Ok(())
}
