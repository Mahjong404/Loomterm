use std::{io, ptr::null_mut};

use windows_sys::Win32::System::{JobObjects::IsProcessInJob, Threading::GetCurrentProcess};

pub fn require_independent_host() {
    let mut assigned = 0;
    // SAFETY: the pseudo-handle is valid and a null Job checks membership in any Job.
    let result = unsafe { IsProcessInJob(GetCurrentProcess(), null_mut(), &mut assigned) };
    assert_ne!(result, 0, "IsProcessInJob: {}", io::Error::last_os_error());
    assert_eq!(
        assigned, 0,
        "BLOCKED_ENV: the Rust test process is still in a Windows Job"
    );
    eprintln!(
        "Rust test PID={} is outside every Windows Job.",
        std::process::id()
    );
}
