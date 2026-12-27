//! Shared Local/Service admission. Never trust a PID or an in-process handle value
//! from a request. The peer is pinned when the pipe connection is accepted.
use loom_core::{ErrorCode, LoomError};
use loom_platform::ipc::Peer;
use loomterm_runtime::term::{Pty, RuntimeConfig, TerminalPalette, pty};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle},
    System::Threading::{GetCurrentProcess, GetProcessId},
};

pub(crate) fn adopt(peer: &Peer, payload: &[u64], title: &str) -> Result<Pty, LoomError> {
    let [server, reference, signal, launcher, output, input] = *payload else {
        return Err(LoomError::new(ErrorCode::Conflict, "handoff_payload"));
    };
    let relay = peer.relay_process().map_err(|_| denied())?;
    let copy = |number: u64| -> Result<OwnedHandle, LoomError> {
        // Admit real user-mode handle values only, never Windows pseudo-handles.
        if number == 0 || number > i32::MAX as u64 {
            return Err(denied());
        }
        let mut local = ptr::null_mut();
        // SAFETY: only the live relay's process handle can name the source.
        // DuplicateHandle creates a new non-inheritable handle in this process.
        unsafe {
            if DuplicateHandle(
                relay.as_raw_handle(),
                number as _,
                GetCurrentProcess(),
                &mut local,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            ) == 0
            {
                return Err(denied());
            }
            Ok(OwnedHandle::from_raw_handle(local))
        }
    };
    let launcher = copy(launcher)?;
    // SAFETY: this live duplicate, not a supplied number, names the launcher.
    let pid = unsafe { GetProcessId(launcher.as_raw_handle()) };
    if pid == 0 {
        return Err(denied());
    }
    let raw = alacritty_terminal::tty::handoff_with_pipes(
        copy(server)?,
        copy(reference)?,
        copy(signal)?,
        copy(output)?,
        copy(input)?,
    )
    .map_err(|_| LoomError::new(ErrorCode::ProviderUnavailable, "handoff_pack"))?;
    let (pty, _, _) = pty::adopt(
        raw,
        launcher,
        pid,
        None,
        title.to_owned(),
        RuntimeConfig::default(),
        TerminalPalette::default(),
    )
    .map_err(|_| LoomError::new(ErrorCode::ProviderUnavailable, "handoff_adopt"))?;
    Ok(pty)
}

fn denied() -> LoomError {
    LoomError::new(ErrorCode::AccessDenied, "handoff_peer")
}
