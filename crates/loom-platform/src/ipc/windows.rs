//! Adapted from crates/daemon/src/platform/windows/pipe.rs.
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::task::{Wake, Waker};
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_HANDLE_EOF, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED,
    ERROR_SEM_TIMEOUT, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_DATA,
    FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, READ_CONTROL, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

use super::Peer;
use super::security::{SecurityDescriptor, current_user_sid, verify_owner, wide};
#[path = "windows_process.rs"]
mod process;
pub use process::Origin;
pub(super) use process::{Process, identify, parent};

pub struct Endpoint {
    name: Vec<u16>,
    sid: String,
}

impl Endpoint {
    pub fn new(label: &str) -> io::Result<Self> {
        super::check_name(label)?;
        let sid = current_user_sid()?;
        let name = wide(&format!(r"\\.\pipe\{label}"));
        Ok(Self { name, sid })
    }

    pub fn bind(&self) -> io::Result<Server> {
        let security = SecurityDescriptor::for_user(&self.sid)?;
        let pipe = match create_pipe(&self.name, &security, true) {
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
                return Err(io::Error::new(io::ErrorKind::AddrInUse, error));
            }
            result => result?,
        };
        Ok(Server {
            wake: Arc::new(InboxEvent(create_event(false)?)),
            name: self.name.clone(),
            sid: self.sid.clone(),
            pipe,
        })
    }

    pub fn connect(&self, deadline: Instant) -> io::Result<Connection> {
        loop {
            let timeout = timeout_ms(deadline);
            if timeout == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // SAFETY: name is null-terminated and the new handle is non-inheritable.
            let pipe = unsafe {
                CreateFileW(
                    self.name.as_ptr(),
                    FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            if pipe != INVALID_HANDLE_VALUE {
                // SAFETY: CreateFileW transfers exactly one live handle on success.
                let handle = unsafe { OwnedHandle::from_raw_handle(pipe) };
                verify_owner(&handle, &self.sid)?;
                let mut pid = 0;
                // SAFETY: the open pipe remains live for the query. Verify
                // the serving process token as well as the ACL owner.
                if unsafe { GetNamedPipeServerProcessId(handle.as_raw_handle(), &mut pid) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                let host = Process::open(pid)?;
                host.identity()?;
                let mut connection = Connection::new(handle, deadline)?;
                connection.host = Some(host);
                return Ok(connection);
            }

            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) {
                return Err(error);
            }
            // SAFETY: the name is null-terminated and timeout is bounded by the absolute deadline.
            if unsafe { WaitNamedPipeW(self.name.as_ptr(), timeout) } == 0 {
                let error = io::Error::last_os_error();
                return if error.raw_os_error() == Some(ERROR_SEM_TIMEOUT as i32) {
                    Err(io::ErrorKind::TimedOut.into())
                } else {
                    Err(error)
                };
            }
        }
    }
}

pub struct Server {
    wake: Arc<InboxEvent>,
    name: Vec<u16>,
    sid: String,
    pipe: Connection,
}

struct InboxEvent(OwnedHandle);
impl Wake for InboxEvent {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        // SAFETY: the Arc pins the event even after listener shutdown.
        unsafe {
            SetEvent(self.0.as_raw_handle());
        }
    }
}

impl Server {
    /// Auto-reset edges coalesce. The host drains its queue before waiting,
    /// so a notification between try_recv and accept remains observable.
    pub fn inbox_waker(&self) -> Waker {
        Waker::from(self.wake.clone())
    }

    /// Wait for one connection up to the absolute deadline. A timeout
    /// cancels and joins the pending accept before another accept may start.
    pub fn accept(&mut self, deadline: Instant) -> io::Result<Option<Connection>> {
        loop {
            let mut operation = self.pipe.operation()?;
            let pipe = self.pipe.handle.as_raw_handle();
            // SAFETY: the overlapped operation is completed or canceled before it goes out of scope.
            if unsafe { ConnectNamedPipe(pipe, &mut operation) } != 0 {
                return self.take_client();
            }
            match io::Error::last_os_error()
                .raw_os_error()
                .map(|code| code as u32)
            {
                Some(ERROR_PIPE_CONNECTED) => return self.take_client(),
                Some(ERROR_NO_DATA) => self.pipe.disconnect()?,
                Some(ERROR_IO_PENDING) => {
                    let events = [self.pipe.event.as_raw_handle(), self.wake.0.as_raw_handle()];
                    // SAFETY: both handles live through the wait. A queued
                    // request takes the same cancellation path as a timeout,
                    // including accepting a connection that wins the race.
                    let result = unsafe {
                        WaitForMultipleObjects(2, events.as_ptr(), 0, timeout_ms(deadline))
                    };
                    if result == WAIT_OBJECT_0 {
                        match complete(pipe, &operation, false) {
                            Ok(_) => return self.take_client(),
                            Err(error) if pipe_closed(&error) => self.pipe.disconnect()?,
                            Err(error) => return Err(error),
                        }
                    } else {
                        let wait_error = (result == WAIT_FAILED).then(io::Error::last_os_error);
                        match cancel_and_complete(pipe, &operation) {
                            Ok(_) => return self.take_client(),
                            Err(error) if pipe_closed(&error) => self.pipe.disconnect()?,
                            Err(error)
                                if error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) => {
                            }
                            Err(error) => return Err(error),
                        }
                        return wait_error.map_or(Ok(None), Err);
                    }
                }
                _ => return Err(io::Error::last_os_error()),
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
        }
    }

    fn take_client(&mut self) -> io::Result<Option<Connection>> {
        // Keep the pipe name continuously owned as the accepted instance moves to its worker.
        let replacement =
            create_pipe(&self.name, &SecurityDescriptor::for_user(&self.sid)?, false)?;
        let mut client = std::mem::replace(&mut self.pipe, replacement);
        client.disconnect_on_drop = true;
        let mut pid = 0;
        // SAFETY: the just-accepted server instance is live. The ACL already
        // requires this user. An inaccessible client cannot gain permissions.
        if unsafe { GetNamedPipeClientProcessId(client.handle.as_raw_handle(), &mut pid) } != 0 {
            client.peer = Peer::capture(pid).ok();
        }
        Ok(Some(client))
    }
}

pub struct Connection {
    host: Option<Process>,
    peer: Option<Peer>,
    handle: OwnedHandle,
    event: OwnedHandle,
    deadline: Instant,
    disconnect_on_drop: bool,
}

impl Connection {
    pub(crate) fn is_install_target(&self, root: &std::path::Path, pid: u32) -> bool {
        self.is_installed_host(root)
            && self
                .host
                .as_ref()
                .is_some_and(|p| p.identity().is_ok_and(|id| id.pid == pid))
    }

    pub(crate) fn take_updater(&mut self, root: &std::path::Path) -> Option<Peer> {
        self.peer
            .take()
            .filter(|p| p.process.matches_image(root, &["loomterm-updater.exe"]))
    }

    /// A relay may only offer handle numbers to a live host alongside itself.
    pub fn is_installed_host(&self, install: &std::path::Path) -> bool {
        self.host.as_ref().is_some_and(|host| {
            host.matches_image(install, &["loomterm-service.exe", "loomterm-desktop.exe"])
        })
    }

    pub fn peer(&self) -> Option<&Peer> {
        self.peer.as_ref()
    }

    fn new(handle: OwnedHandle, deadline: Instant) -> io::Result<Self> {
        Ok(Self {
            handle,
            event: create_event(true)?,
            host: None,
            deadline,
            disconnect_on_drop: false,
            peer: None,
        })
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    pub fn finish_response(&mut self) -> io::Result<()> {
        // The client closes after reading its complete response. Bound the wait for a slow client.
        if self.read(&mut [0])? == 0 {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected control client to close",
            ))
        }
    }

    fn disconnect(&self) -> io::Result<()> {
        // SAFETY: operations through the server side are finished before disconnecting it.
        if unsafe { DisconnectNamedPipe(self.handle.as_raw_handle()) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if pipe_closed(&error) {
            Ok(())
        } else {
            Err(error)
        }
    }

    fn operation(&self) -> io::Result<OVERLAPPED> {
        // SAFETY: each connection issues at most one operation at a time through its private event.
        if unsafe { ResetEvent(self.event.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..OVERLAPPED::default()
        })
    }

    fn transfer(&self, issue: impl FnOnce(HANDLE, &mut OVERLAPPED) -> i32) -> io::Result<usize> {
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut operation = self.operation()?;
        let handle = self.handle.as_raw_handle();
        if issue(handle, &mut operation) != 0 {
            return complete(handle, &operation, false);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }

        // SAFETY: the connection owns the event, and the buffer and operation stay in scope.
        let result =
            unsafe { WaitForSingleObject(self.event.as_raw_handle(), timeout_ms(self.deadline)) };
        if result == WAIT_OBJECT_0 {
            return complete(handle, &operation, false);
        }
        let wait_error = if result == WAIT_TIMEOUT {
            io::ErrorKind::TimedOut.into()
        } else {
            io::Error::last_os_error()
        };
        match cancel_and_complete(handle, &operation) {
            Err(error) if error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) => {
                Err(wait_error)
            }
            result => result,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if self.disconnect_on_drop {
            let _ = self.disconnect();
        }
    }
}

impl Read for Connection {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // SAFETY: the mutable buffer stays live until transfer completes or cancels the operation.
        match self.transfer(|pipe, operation| unsafe {
            ReadFile(
                pipe,
                buffer.as_mut_ptr(),
                buffer.len().min(u32::MAX as usize) as u32,
                null_mut(),
                operation,
            )
        }) {
            Err(error) if pipe_closed(&error) => Ok(0),
            result => result,
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        // SAFETY: the buffer stays live until transfer completes or cancels the operation.
        self.transfer(|pipe, operation| unsafe {
            WriteFile(
                pipe,
                buffer.as_ptr(),
                buffer.len().min(u32::MAX as usize) as u32,
                null_mut(),
                operation,
            )
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn create_pipe(name: &[u16], security: &SecurityDescriptor, first: bool) -> io::Result<Connection> {
    let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        flags |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: the name and security descriptor stay live during handle creation.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            flags,
            PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            50,
            &security.attributes(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: success transfers a newly created pipe handle.
    Connection::new(
        unsafe { OwnedHandle::from_raw_handle(handle) },
        Instant::now(),
    )
}

fn create_event(manual_reset: bool) -> io::Result<OwnedHandle> {
    // SAFETY: null options create a non-inheritable unnamed event.
    let handle = unsafe { CreateEventW(null(), i32::from(manual_reset), 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: success transfers a newly created event handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn complete(handle: HANDLE, operation: &OVERLAPPED, wait: bool) -> io::Result<usize> {
    let mut bytes = 0;
    // SAFETY: the handle and operation remain live. bytes is a valid result slot.
    if unsafe { GetOverlappedResult(handle, operation, &mut bytes, i32::from(wait)) } != 0 {
        Ok(bytes as usize)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn cancel_and_complete(handle: HANDLE, operation: &OVERLAPPED) -> io::Result<usize> {
    // SAFETY: cancellation can race with completion. Wait for the final result before the
    // OVERLAPPED and any user buffer go out of scope, even if the cancellation call fails.
    unsafe {
        CancelIoEx(handle, operation);
    }
    complete(handle, operation, true)
}

fn pipe_closed(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED | ERROR_HANDLE_EOF)
    )
}

fn timeout_ms(deadline: Instant) -> u32 {
    super::remaining_millis(deadline, INFINITE - 1)
}
