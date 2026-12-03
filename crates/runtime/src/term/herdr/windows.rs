use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Instant,
};

use anyhow::Context as _;
use windows_sys::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY, HANDLE, WAIT_TIMEOUT},
    Storage::FileSystem::{FILE_FLAG_OVERLAPPED, ReadFile, SECURITY_IDENTIFICATION, WriteFile},
    System::{
        IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
        Pipes::WaitNamedPipeW,
        Threading::CreateEventW,
    },
};

use super::{Invocation, SNAPSHOT, WAIT, follows, read_reply};
use crate::term::{
    procs::{launch, processes},
    pty::HerdrTarget,
};

pub(super) type Pid = u32;

/// The herdr processes at or under the session's shell, nearest first.
pub(super) type Program = Vec<Pid>;

/// herdr's executable.
const HERDR: &str = "herdr.exe";

/// The session's shell: Windows has no foreground group, so herdr is sought under it.
pub(super) fn leader(target: &HerdrTarget) -> Pid {
    target.pid()
}

pub(super) fn capture() -> io::Result<Processes> {
    Ok(Processes::from_entries(&processes()?))
}

#[derive(Default)]
pub(super) struct Processes {
    children: HashMap<Pid, Vec<Pid>>,
    clients: HashSet<Pid>,
}

impl Processes {
    pub(super) fn from_entries(processes: &[(Pid, Pid, String)]) -> Self {
        let clients: HashSet<_> = processes
            .iter()
            .filter_map(|(pid, _, name)| name.eq_ignore_ascii_case(HERDR).then_some(*pid))
            .collect();
        if clients.is_empty() {
            return Self::default();
        }
        let mut children = HashMap::<_, Vec<_>>::new();
        for &(pid, parent, _) in processes {
            children.entry(parent).or_default().push(pid);
        }
        Self { children, clients }
    }

    /// The nearest herdr processes; their descendants belong to their own sessions.
    pub(super) fn herdrs(&self, root: Pid) -> Vec<Pid> {
        if self.clients.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::from([root]);
        let (mut under, mut found, mut at) = (vec![root], Vec::new(), 0);
        while let Some(&pid) = under.get(at) {
            at += 1;
            if self.clients.contains(&pid) {
                found.push(pid);
            } else if let Some(children) = self.children.get(&pid) {
                // A stale parent PID can point back to an already visited process.
                under.extend(children.iter().copied().filter(|child| seen.insert(*child)));
            }
        }
        found
    }
}

/// The socket of the herdr server whose terminal client is among `herdrs`; a server or a command is passed by.
pub(super) fn client(herdrs: Program) -> anyhow::Result<Option<PathBuf>> {
    pick(herdrs.into_iter().map(|pid| (pid, launch(pid))))
}

/// The first terminal client's socket in `reads`; with none, a failed read is the error, so it is tried again.
pub(super) fn pick(
    reads: impl IntoIterator<Item = (Pid, io::Result<Invocation>)>,
) -> anyhow::Result<Option<PathBuf>> {
    let mut unread = None;
    for (pid, read) in reads {
        match read.with_context(|| format!("herdr: process {pid} does not read")) {
            // herdr names its pipe after the socket's path as written, relative or not.
            Ok((args, env)) => {
                if let Some(socket) = follows(&args, &env)? {
                    return Ok(Some(socket));
                }
            }
            Err(error) => {
                unread.get_or_insert(error);
            }
        }
    }
    unread.map_or(Ok(None), Err)
}

/// herdr's folder without `XDG_CONFIG_HOME`, as herdr finds it on Windows.
pub(super) fn home(env: &HashMap<String, OsString>) -> anyhow::Result<PathBuf> {
    if let Some(data) = env.get("APPDATA") {
        return Ok(PathBuf::from(data).join("herdr"));
    }
    if let Some(profile) = env.get("USERPROFILE") {
        return Ok(PathBuf::from(profile).join(r"AppData\Roaming\herdr"));
    }
    let home = env
        .get("HOME")
        .context("herdr: its client has no APPDATA, USERPROFILE or HOME")?;
    Ok(PathBuf::from(home).join(".config/herdr"))
}

fn connect(socket: &Path, deadline: Instant) -> io::Result<File> {
    let pipe = format!(r"\\.\pipe\{}", socket.to_string_lossy());
    // Identification only: the pipe's server may not act as this user.
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&pipe)
    };
    match open() {
        Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
            let name: Vec<u16> = OsStr::new(&pipe).encode_wide().chain([0]).collect();
            // SAFETY: `name` ends with a NUL.
            if unsafe { WaitNamedPipeW(name.as_ptr(), remaining_ms(deadline)?) } == 0 {
                return Err(io::Error::last_os_error());
            }
            open()
        }
        opened => opened,
    }
}

pub(super) fn exchange(socket: &Path) -> io::Result<String> {
    let deadline = Instant::now() + WAIT;
    let stream = connect(socket, deadline)?;
    let pipe = stream.as_raw_handle();
    // SAFETY: This creates an unnamed, non-inheritable event.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: A successful CreateEventW returns an owned handle.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut request = SNAPSHOT;
    while !request.is_empty() {
        let written = transfer(pipe, &event, deadline, |operation| {
            // SAFETY: transfer completes or cancels the operation before returning.
            unsafe {
                WriteFile(
                    pipe,
                    request.as_ptr(),
                    request.len() as u32,
                    null_mut(),
                    operation,
                )
            }
        })?;
        if written == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        request = &request[written..];
    }
    read_reply(|buffer| {
        let result = transfer(pipe, &event, deadline, |operation| {
            // SAFETY: transfer completes or cancels the operation before returning.
            unsafe {
                ReadFile(
                    pipe,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    null_mut(),
                    operation,
                )
            }
        });
        match result {
            Err(error) if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            result => result,
        }
    })
}

fn remaining_ms(deadline: Instant) -> io::Result<u32> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(remaining.as_millis().max(1) as u32)
}

fn transfer(
    pipe: HANDLE,
    event: &OwnedHandle,
    deadline: Instant,
    start: impl FnOnce(&mut OVERLAPPED) -> i32,
) -> io::Result<usize> {
    let timeout = remaining_ms(deadline)?;
    let mut operation = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..OVERLAPPED::default()
    };
    if start(&mut operation) == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
    }
    let mut bytes = 0;
    // SAFETY: The pipe, event, OVERLAPPED and user buffer live until this operation completes.
    if unsafe { GetOverlappedResultEx(pipe, &operation, &mut bytes, timeout, 0) } == 0 {
        let error = io::Error::last_os_error();
        // SAFETY: Cancellation is asynchronous. Complete the operation even if cancellation
        // races with a finished transfer so the stack storage outlives all access.
        unsafe {
            CancelIoEx(pipe, &operation);
            GetOverlappedResult(pipe, &operation, &mut bytes, 1);
        }
        if error.raw_os_error() == Some(WAIT_TIMEOUT as i32) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        return Err(error);
    }
    Ok(bytes as usize)
}
