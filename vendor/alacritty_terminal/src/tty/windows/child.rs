// Loomterm owns the wait callback and process handle through teardown.
use std::ffi::c_void;
use std::io::Error;
use std::num::NonZeroU32;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use polling::os::iocp::{CompletionPacket, PollerIocpExt};
use polling::{Event, Poller};

use windows_sys::Win32::Foundation::{BOOLEAN, FALSE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessId, INFINITE, RegisterWaitForSingleObject, TerminateProcess,
    UnregisterWaitEx, WT_EXECUTEINWAITTHREAD, WT_EXECUTEONLYONCE, WaitForSingleObject,
};

use crate::tty::ChildEvent;

struct Interest {
    poller: Arc<Poller>,
    event: Event,
}

struct ChildExitSender {
    sender: mpsc::Sender<ChildEvent>,
    state: Mutex<WatchState>,
    child_handle: AtomicPtr<c_void>,
}

#[derive(Default)]
struct WatchState {
    interest: Option<Interest>,
    exited: bool,
}

/// WinAPI callback to run when child process exits.
extern "system" fn child_exit_callback(ctx: *mut c_void, timed_out: BOOLEAN) {
    if timed_out != 0 {
        return;
    }

    // The watcher keeps the allocation until the wait and every callback have finished.
    let event_tx = unsafe { &*ctx.cast::<ChildExitSender>() };

    let mut exit_code = 0_u32;
    let child_handle = event_tx.child_handle.load(Ordering::Relaxed) as HANDLE;
    let status = unsafe { GetExitCodeProcess(child_handle, &mut exit_code) };
    let exit_status = if status == FALSE { None } else { Some(ExitStatus::from_raw(exit_code)) };
    event_tx.sender.send(ChildEvent::Exited(exit_status)).ok();

    let mut state = event_tx.state.lock().unwrap();
    state.exited = true;
    if let Some(interest) = state.interest.as_ref() {
        interest.poller.post(CompletionPacket::new(interest.event)).ok();
    }
}

pub struct ChildExitWatcher {
    wait_handle: AtomicPtr<c_void>,
    event_rx: mpsc::Receiver<ChildEvent>,
    pid: Option<NonZeroU32>,
    callback: Option<Box<ChildExitSender>>,
    /// A handle the watcher closes once its wait is gone.
    owned: Option<OwnedHandle>,
}

impl ChildExitWatcher {
    pub fn new(child_handle: HANDLE) -> Result<ChildExitWatcher, Error> {
        Self::watch(child_handle, None)
    }

    /// Watches `handle`, closing it when the watcher drops.
    pub fn owning(handle: OwnedHandle) -> Result<ChildExitWatcher, Error> {
        Self::watch(handle.as_raw_handle() as HANDLE, Some(handle))
    }

    fn watch(child_handle: HANDLE, owned: Option<OwnedHandle>) -> Result<ChildExitWatcher, Error> {
        let (event_tx, event_rx) = mpsc::channel();

        let mut wait_handle: HANDLE = ptr::null_mut();
        let sender_ref = Box::new(ChildExitSender {
            sender: event_tx,
            state: Mutex::default(),
            child_handle: AtomicPtr::from(child_handle),
        });

        let success = unsafe {
            RegisterWaitForSingleObject(
                &mut wait_handle,
                child_handle,
                Some(child_exit_callback),
                ptr::from_ref(sender_ref.as_ref()).cast_mut().cast(),
                INFINITE,
                WT_EXECUTEINWAITTHREAD | WT_EXECUTEONLYONCE,
            )
        };

        if success == 0 {
            Err(Error::last_os_error())
        } else {
            let pid = unsafe { NonZeroU32::new(GetProcessId(child_handle)) };
            Ok(ChildExitWatcher {
                event_rx,
                pid,
                callback: Some(sender_ref),
                wait_handle: AtomicPtr::from(wait_handle),
                owned,
            })
        }
    }

    pub fn event_rx(&self) -> &mpsc::Receiver<ChildEvent> {
        &self.event_rx
    }

    pub fn register(&self, poller: &Arc<Poller>, event: Event) {
        let mut state = self.callback.as_ref().unwrap().state.lock().unwrap();
        state.interest = Some(Interest { poller: poller.clone(), event });
        if state.exited {
            poller.post(CompletionPacket::new(event)).ok();
        }
    }

    pub fn deregister(&self) {
        self.callback.as_ref().unwrap().state.lock().unwrap().interest = None;
    }

    /// Retrieve the process handle of the underlying child process.
    ///
    /// This function does **not** pass ownership of the raw handle to you,
    /// and the handle is only guaranteed to be valid while the hosted application
    /// has not yet been destroyed.
    ///
    /// If you terminate the process using this handle, the terminal will get a
    /// timeout error, and the child watcher will emit an `Exited` event.
    pub fn raw_handle(&self) -> HANDLE {
        self.callback.as_ref().unwrap().child_handle.load(Ordering::Relaxed) as HANDLE
    }

    /// Retrieve the Process ID associated to the underlying child process.
    pub fn pid(&self) -> Option<NonZeroU32> {
        self.pid
    }

    pub(super) fn wait_for_exit(&self, spawned: bool) {
        // The owned process handle stays open during this wait on the PTY worker.
        let handle = self.raw_handle();
        if spawned {
            match unsafe { WaitForSingleObject(handle, 250) } {
                WAIT_OBJECT_0 => return,
                WAIT_TIMEOUT => {
                    // The console has closed. A work process that missed attachment may still live.
                    if unsafe { TerminateProcess(handle, 1) } == FALSE
                        && unsafe { WaitForSingleObject(handle, 0) } != WAIT_OBJECT_0
                    {
                        log::error!("terminating a detached work process: {}", Error::last_os_error());
                    }
                },
                _ => {},
            }
        }
        if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0 {
            log::error!("waiting for console process: {}", Error::last_os_error());
        }
    }
}

impl Drop for ChildExitWatcher {
    fn drop(&mut self) {
        let wait = self.wait_handle.load(Ordering::Relaxed) as HANDLE;
        // SAFETY: called off the callback thread with a registered wait. Keep both objects on failure.
        if unsafe { UnregisterWaitEx(wait, INVALID_HANDLE_VALUE) } == FALSE {
            log::error!("unregistering console process wait: {}", Error::last_os_error());
            std::mem::forget(self.callback.take());
            std::mem::forget(self.owned.take());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsRawHandle;
    use std::process::Command;
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::PTY_CHILD_EVENT_TOKEN;
    use super::*;

    #[test]
    pub fn event_is_emitted_when_child_exits() {
        const WAIT_TIMEOUT: Duration = Duration::from_millis(200);

        let poller = Arc::new(Poller::new().unwrap());

        let mut child = Command::new("cmd.exe").spawn().unwrap();
        let child_exit_watcher = ChildExitWatcher::new(child.as_raw_handle() as HANDLE).unwrap();
        child_exit_watcher.register(&poller, Event::readable(PTY_CHILD_EVENT_TOKEN));

        child.kill().unwrap();

        // Poll for the event or fail with timeout if nothing has been sent.
        let mut events = polling::Events::new();
        poller.wait(&mut events, Some(WAIT_TIMEOUT)).unwrap();
        assert_eq!(events.iter().next().unwrap().key, PTY_CHILD_EVENT_TOKEN);
        // Verify that at least one `ChildEvent::Exited` was received.
        let expected_status = ExitStatus::from_raw(1);
        assert_eq!(
            child_exit_watcher.event_rx().try_recv(),
            Ok(ChildEvent::Exited(Some(expected_status)))
        );
    }
}
