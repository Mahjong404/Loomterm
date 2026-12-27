use std::{
    collections::HashMap,
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[cfg(not(target_os = "macos"))]
use std::os::fd::OwnedFd;

use anyhow::Context as _;

use super::{SNAPSHOT, WAIT, follows, read_reply};
use crate::term::{
    pty::HerdrTarget,
    unix::{launch, path},
};

pub(super) type Pid = i32;

/// The foreground's group and its leader's executable: an exec keeps the group and swaps the program.
pub(super) type Program = (Pid, Option<PathBuf>);

/// herdr's executable.
const HERDR: &str = "herdr";

/// The process group leading the session's foreground.
pub(super) fn leader(target: &HerdrTarget) -> io::Result<Option<Pid>> {
    target.foreground()
}

pub(super) fn running(group: Pid) -> io::Result<Program> {
    Ok((group, path(group).ok()))
}

/// The socket of the herdr server whose terminal client leads process group `group`, if it is one.
pub(super) fn client((group, exe): Program) -> anyhow::Result<Option<PathBuf>> {
    let Some(exe) = exe else {
        log::debug!("herdr: process {group}, another user's or gone, does not read");
        return Ok(None);
    };
    if !exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(HERDR))
    {
        return Ok(None);
    }
    let (args, env) =
        launch(group).with_context(|| format!("herdr: process {group} does not read"))?;
    let Some(socket) = follows(&args, &env)? else {
        return Ok(None);
    };
    if socket.is_absolute() {
        return Ok(Some(socket));
    }
    // herdr reads a relative socket from its client's folder.
    let folder =
        cwd(group).with_context(|| format!("herdr: process {group}'s folder does not read"))?;
    Ok(Some(folder.join(socket)))
}

/// herdr's folder without `XDG_CONFIG_HOME`.
pub(super) fn home(env: &HashMap<String, OsString>) -> anyhow::Result<PathBuf> {
    let home = env.get("HOME").context("herdr: its client has no HOME")?;
    Ok(PathBuf::from(home).join(".config/herdr"))
}

/// herdr's socket, which must answer within `WAIT`.
pub(super) fn exchange(socket: &Path) -> io::Result<String> {
    use socket2::{Domain, SockAddr, Socket, Type};
    let deadline = Instant::now() + WAIT;
    let stream = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    let address = SockAddr::unix(socket)?;
    let mut stream = match stream.connect_timeout(&address, WAIT) {
        Ok(()) => UnixStream::from(OwnedFd::from(stream)),
        #[cfg(target_os = "macos")]
        // macOS can reject a nonblocking AF_UNIX connect with EINVAL. The standard blocking
        // connect is a local syscall and preserves the same behavior for a ready herdr server.
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => UnixStream::connect(socket)?,
        Err(error) => return Err(error),
    };
    let remaining = || -> io::Result<Duration> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left == Duration::ZERO {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(left)
        }
    };
    let mut request = SNAPSHOT;
    while !request.is_empty() {
        stream.set_write_timeout(Some(remaining()?))?;
        let written = stream.write(request)?;
        if written == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        request = &request[written..];
    }
    read_reply(|buffer| {
        stream.set_read_timeout(Some(remaining()?))?;
        stream.read(buffer)
    })
}

#[cfg(target_os = "linux")]
pub(super) fn cwd(pid: Pid) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd"))
}

#[cfg(target_os = "macos")]
pub(super) fn cwd(pid: Pid) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    // SAFETY: the struct is plain C data, valid zeroed.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: `info` holds the size given.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    if read <= 0 {
        return Err(io::Error::last_os_error());
    }
    if read != size {
        return Err(io::Error::other(format!(
            "proc_pidinfo read {read} of {size} bytes"
        )));
    }
    let path = info
        .pvi_cdir
        .vip_path
        .iter()
        .flatten()
        .map(|byte| *byte as u8);
    Ok(PathBuf::from(OsString::from_vec(
        path.take_while(|byte| *byte != 0).collect(),
    )))
}
