mod pipe;
mod process;
mod security;

use std::io;
use std::process::Command;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, GetCurrentProcess,
};

pub(crate) use pipe::{Connection, Endpoint, Server, WakeHandle};
use process::DaemonProcess;

pub(crate) fn spawn_daemon(command: &mut Command) -> io::Result<DaemonProcess> {
    let flag = in_job(current_process())
        .and_then(|assigned| {
            if assigned {
                job_limits().map(breakaway_flag)
            } else {
                Ok(0)
            }
        })
        .unwrap_or(0);

    let spawn = |flag| {
        DaemonProcess::spawn(
            command.get_program(),
            command.get_args(),
            CREATE_NO_WINDOW | flag,
        )
    };
    match spawn(flag) {
        Err(error)
            if flag == CREATE_BREAKAWAY_FROM_JOB
                && error.raw_os_error()
                    == Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32) =>
        {
            spawn(0)
        }
        result => result,
    }
}

fn breakaway_flag(limits: u32) -> u32 {
    // A silent breakaway can leave the child in an ancestor that requires an explicit request.
    if limits & JOB_OBJECT_LIMIT_BREAKAWAY_OK != 0 {
        CREATE_BREAKAWAY_FROM_JOB
    } else {
        0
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_policy_selects_the_permitted_creation_mode() {
        let explicit = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let silent = windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        assert_eq!(breakaway_flag(explicit | silent), CREATE_BREAKAWAY_FROM_JOB);
        assert_eq!(breakaway_flag(explicit), CREATE_BREAKAWAY_FROM_JOB);
        assert_eq!(breakaway_flag(silent), 0);
        assert_eq!(breakaway_flag(0), 0);
    }
}
