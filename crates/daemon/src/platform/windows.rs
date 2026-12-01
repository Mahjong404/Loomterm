mod pipe;
mod process;
mod security;

use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::Command;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, GetCurrentProcess,
};

pub(crate) use pipe::{Connection, Endpoint, Server, WakeHandle};
use process::DaemonProcess;

pub(crate) fn spawn_detached(command: &mut Command, strict: bool) -> io::Result<DaemonProcess> {
    let policy = in_job(current_process()).and_then(|assigned| {
        if assigned {
            job_limits().and_then(breakaway_flag)
        } else {
            Ok(0)
        }
    });
    let flag = match policy {
        Ok(flag) => flag,
        Err(_) if !strict => 0,
        Err(error) => return Err(error),
    };

    let spawn = |flag| {
        DaemonProcess::spawn(
            command.get_program(),
            command.get_args(),
            CREATE_NO_WINDOW | flag,
        )
    };
    let child = match spawn(flag) {
        Err(error)
            if !strict
                && flag == CREATE_BREAKAWAY_FROM_JOB
                && error.raw_os_error()
                    == Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32) =>
        {
            spawn(0)?
        }
        result => result?,
    };
    if !strict {
        return Ok(child);
    }
    let error = match in_job(child.0.as_raw_handle()) {
        Ok(false) => return Ok(child),
        Ok(true) => job_error("created Daemon process is still in a Job"),
        Err(error) => error,
    };
    // A nested parent Job can still capture the child after it breaks away from the inner Job.
    if child.try_wait()?.is_none() {
        child.terminate()?;
    }
    Err(error)
}

fn breakaway_flag(limits: u32) -> io::Result<u32> {
    // A silent breakaway can leave the child in an ancestor that requires an explicit request.
    if limits & JOB_OBJECT_LIMIT_BREAKAWAY_OK != 0 {
        Ok(CREATE_BREAKAWAY_FROM_JOB)
    } else if limits & JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK != 0 {
        Ok(0)
    } else {
        Err(job_error("launcher immediate Job prohibits breakaway"))
    }
}

pub(crate) fn lifecycle(strict: bool) -> io::Result<crate::protocol::Lifecycle> {
    use crate::protocol::Lifecycle;
    match in_job(current_process()) {
        Ok(false) => Ok(Lifecycle::Independent),
        Ok(true) if strict => Err(job_error("serve process is still in a Job")),
        Ok(true) => match job_limits() {
            Ok(limits) if limits & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0 => {
                Ok(Lifecycle::HostManagedKillOnClose)
            }
            _ => Ok(Lifecycle::HostManaged),
        },
        Err(error) if strict => Err(error),
        Err(_) => Ok(Lifecycle::Unknown),
    }
}

fn current_process() -> HANDLE {
    // SAFETY: GetCurrentProcess returns a pseudo-handle valid until this process exits.
    unsafe { GetCurrentProcess() }
}

fn in_job(process: HANDLE) -> io::Result<bool> {
    let mut assigned = 0;
    // SAFETY: caller retains the process handle. A null Job tests membership in any Job.
    if unsafe { IsProcessInJob(process, null_mut(), &mut assigned) } != 0 {
        Ok(assigned != 0)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn job_limits() -> io::Result<u32> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: null selects the current process's Job. The output buffer has the selected layout.
    let result = unsafe {
        QueryInformationJobObject(
            null_mut(),
            JobObjectExtendedLimitInformation,
            (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
            null_mut(),
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(limits.BasicLimitInformation.LimitFlags)
    }
}

fn job_error(reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("Windows Job policy: {reason}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_policy_selects_the_permitted_creation_mode() {
        let explicit = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let silent = JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        assert_eq!(
            breakaway_flag(explicit | silent).unwrap(),
            CREATE_BREAKAWAY_FROM_JOB
        );
        assert_eq!(breakaway_flag(explicit).unwrap(), CREATE_BREAKAWAY_FROM_JOB);
        assert_eq!(breakaway_flag(silent).unwrap(), 0);
        assert_eq!(
            breakaway_flag(0).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
