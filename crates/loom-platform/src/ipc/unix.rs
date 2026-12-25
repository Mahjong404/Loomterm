//! Adapted from crates/daemon/src/platform/unix.rs.
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Instant;

use socket2::{Domain, SockAddr, Socket, Type};

use super::Peer;
#[path = "unix_process.rs"]
mod process;
pub use process::Origin;
pub(super) use process::{Process, identify, parent};

pub struct Endpoint {
    directory: PathBuf,
    socket: PathBuf,
    lock: PathBuf,
}

impl Endpoint {
    pub fn new(label: &str) -> io::Result<Self> {
        super::check_name(label)?;
        // Do not depend on inherited TMPDIR or HOME for caller discovery.
        // SAFETY: geteuid reads the current effective UID.
        let directory = PathBuf::from(format!("/tmp/loomterm-{}", unsafe { libc::geteuid() }));
        let socket = directory.join(label);
        let lock = directory.join(format!("{label}.lock"));
        SockAddr::unix(&socket)?;
        Ok(Self {
            directory,
            socket,
            lock,
        })
    }

    pub fn bind(&self) -> io::Result<Server> {
        match DirBuilder::new().mode(0o700).create(&self.directory) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        private_directory(&self.directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.lock)?;
        if !lock.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid service lock file",
            ));
        }
        // SAFETY: the owned file keeps the fd alive for the exclusive lock.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::WouldBlock {
                Err(io::Error::new(io::ErrorKind::AddrInUse, error))
            } else {
                Err(error)
            };
        }

        match fs::symlink_metadata(&self.socket) {
            Ok(metadata) if metadata.file_type().is_socket() => fs::remove_file(&self.socket)?,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "service endpoint path is occupied by a non-socket file",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }

        let listener = UnixListener::bind(&self.socket)?;
        let inode = fs::symlink_metadata(&self.socket)?.ino();
        let server = Server {
            listener,
            socket: self.socket.clone(),
            inode,
            _lock: lock,
        };
        server.listener.set_nonblocking(true)?;
        fs::set_permissions(&self.socket, fs::Permissions::from_mode(0o600))?;
        Ok(server)
    }

    pub fn connect(&self, deadline: Instant) -> io::Result<Connection> {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        private_directory(&self.directory)?;
        if !fs::symlink_metadata(&self.socket)?.file_type().is_socket() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.set_nonblocking(true)?;
        match socket.connect(&SockAddr::unix(&self.socket)?) {
            Ok(()) => (),
            Err(error) if error.raw_os_error() == Some(libc::EINPROGRESS) => {
                wait_for(socket.as_raw_fd(), libc::POLLOUT, deadline)?;
                if let Some(error) = socket.take_error()? {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
        let stream = UnixStream::from(OwnedFd::from(socket));
        verify_peer(&stream)?;
        Ok(Connection {
            stream,
            deadline,
            peer: None,
        })
    }
}

pub struct Server {
    listener: UnixListener,
    socket: PathBuf,
    inode: u64,
    _lock: File,
}

impl Server {
    pub fn accept(&mut self, deadline: Instant) -> io::Result<Option<Connection>> {
        loop {
            let mut fds = [poll_fd(self.listener.as_raw_fd(), libc::POLLIN)];
            if !poll(&mut fds, deadline)? {
                return Ok(None);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let Ok(pid) = verify_peer(&stream) else {
                        if Instant::now() >= deadline {
                            return Ok(None);
                        }
                        continue;
                    };
                    stream.set_nonblocking(true)?;
                    let peer = pid.and_then(|pid| Peer::capture(pid).ok());
                    return Ok(Some(Connection {
                        stream,
                        peer,
                        deadline: Instant::now(),
                    }));
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                            | io::ErrorKind::ConnectionAborted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Unlink while still holding the lock. The lock file itself stays at the same inode.
        if fs::symlink_metadata(&self.socket).is_ok_and(|entry| entry.ino() == self.inode) {
            let _ = fs::remove_file(&self.socket);
        }
    }
}

pub struct Connection {
    peer: Option<Peer>,
    stream: UnixStream,
    deadline: Instant,
}

impl Connection {
    pub fn peer(&self) -> Option<&Peer> {
        self.peer.as_ref()
    }
    pub fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    pub fn finish_response(&mut self) -> io::Result<()> {
        self.stream.shutdown(std::net::Shutdown::Write)
    }
}

impl Read for Connection {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if Instant::now() >= self.deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.stream.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    wait_for(self.stream.as_raw_fd(), libc::POLLIN, self.deadline)?;
                }
                result => return result,
            }
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        loop {
            if Instant::now() >= self.deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.stream.write(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    wait_for(self.stream.as_raw_fd(), libc::POLLOUT, self.deadline)?;
                }
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn poll_fd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

fn wait_for(fd: RawFd, events: libc::c_short, deadline: Instant) -> io::Result<()> {
    if poll(&mut [poll_fd(fd, events)], deadline)? {
        Ok(())
    } else {
        Err(io::ErrorKind::TimedOut.into())
    }
}

fn poll(fds: &mut [libc::pollfd], deadline: Instant) -> io::Result<bool> {
    loop {
        let timeout = super::remaining_millis(deadline, i32::MAX as u32) as i32;
        // SAFETY: fds stays writable for the synchronous poll and has the given length.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if ready >= 0 {
            return Ok(ready > 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn private_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    // SAFETY: geteuid reads the current effective UID.
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != 0o700
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn verify_peer(stream: &UnixStream) -> io::Result<Option<u32>> {
    let (uid, gid, pid) = credentials(stream)?;
    // SAFETY: read the caller's effective credentials.
    if (uid, gid) != unsafe { (libc::geteuid(), libc::getegid()) } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(pid.filter(|pid| *pid > 0).map(|pid| pid as u32))
}

#[cfg(target_os = "linux")]
fn credentials(stream: &UnixStream) -> io::Result<(u32, u32, Option<i32>)> {
    let mut credential = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the kernel writes a ucred into an appropriately sized buffer.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credential).cast(),
            &mut size,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if size as usize != size_of::<libc::ucred>() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((credential.uid, credential.gid, Some(credential.pid)))
}

#[cfg(target_os = "macos")]
fn credentials(stream: &UnixStream) -> io::Result<(u32, u32, Option<i32>)> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both credentials have dedicated output slots for a live fd.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut pid = 0i32;
    let mut size = size_of::<i32>() as libc::socklen_t;
    // SAFETY: local peer PID is a pid_t. If the peer has already gone,
    // same-user access has been established but origin remains unknown.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut size,
        )
    };
    Ok((
        uid,
        gid,
        (result == 0 && size as usize == size_of::<i32>()).then_some(pid),
    ))
}
