use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use socket2::{Domain, SockAddr, Socket, Type};

use super::Accept;

pub(crate) struct Endpoint {
    directory: PathBuf,
    socket: PathBuf,
}

impl Endpoint {
    pub(crate) fn new(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "daemon directory must be absolute",
            ));
        }
        DirBuilder::new().mode(0o700).recursive(true).create(path)?;
        let metadata = fs::symlink_metadata(path)?;
        // SAFETY: geteuid takes no arguments and returns the effective security identity.
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "daemon directory must be private and owned by the current user",
            ));
        }
        let directory = path.to_owned();
        let socket = directory.join("control.sock");
        SockAddr::unix(&socket)?;
        Ok(Self { directory, socket })
    }

    pub(crate) fn bind(&self) -> io::Result<Server> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.directory.join("instance.lock"))?;
        if !lock.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid daemon lock file",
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
                    "daemon endpoint path is occupied by a non-socket file",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }

        let (reader, writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let server = Server {
            listener: UnixListener::bind(&self.socket)?,
            socket: self.socket.clone(),
            reader,
            writer: WakeHandle(Arc::new(writer)),
            _lock: lock,
        };
        server.listener.set_nonblocking(true)?;
        fs::set_permissions(&self.socket, fs::Permissions::from_mode(0o600))?;
        Ok(server)
    }

    pub(crate) fn connect(&self, deadline: Instant) -> io::Result<Connection> {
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
        Ok(Connection { stream, deadline })
    }
}

pub(crate) struct Server {
    listener: UnixListener,
    socket: PathBuf,
    reader: UnixStream,
    writer: WakeHandle,
    _lock: File,
}

impl Server {
    pub(crate) fn wake_handle(&self) -> WakeHandle {
        self.writer.clone()
    }

    pub(crate) fn accept(
        &mut self,
        deadline: Option<Instant>,
        allow_connections: bool,
    ) -> io::Result<Accept> {
        let mut fds = [
            poll_fd(self.reader.as_raw_fd(), libc::POLLIN),
            poll_fd(
                if allow_connections {
                    self.listener.as_raw_fd()
                } else {
                    -1
                },
                libc::POLLIN,
            ),
        ];
        loop {
            if !poll(&mut fds, deadline)? {
                return Ok(Accept::TimedOut);
            }
            if fds[0].revents != 0 {
                let mut bytes = [0; 4096];
                loop {
                    match self.reader.read(&mut bytes) {
                        Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                        Ok(count) if count < bytes.len() => return Ok(Accept::Woken),
                        Ok(_) => {}
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            return Ok(Accept::Woken);
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                        Err(error) => return Err(error),
                    }
                }
            }

            match self.listener.accept() {
                Ok((stream, _)) => {
                    if verify_peer(&stream).is_err() {
                        continue;
                    }
                    stream.set_nonblocking(true)?;
                    return Ok(Accept::Connection(Connection {
                        stream,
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
        let _ = fs::remove_file(&self.socket);
    }
}

#[derive(Clone)]
pub(crate) struct WakeHandle(Arc<UnixStream>);

impl WakeHandle {
    pub(crate) fn wake(&self) {
        loop {
            match (&*self.0).write(&[0]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                // A full or closed socket already has a readable peer or no waiter.
                _ => break,
            }
        }
    }
}

pub(crate) struct Connection {
    stream: UnixStream,
    deadline: Instant,
}

impl Connection {
    pub(crate) fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    pub(crate) fn finish_response(&mut self) -> io::Result<()> {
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
    if poll(&mut [poll_fd(fd, events)], Some(deadline))? {
        Ok(())
    } else {
        Err(io::ErrorKind::TimedOut.into())
    }
}

fn poll(fds: &mut [libc::pollfd], deadline: Option<Instant>) -> io::Result<bool> {
    loop {
        let timeout = deadline.map_or(-1, |deadline| {
            super::remaining_millis(deadline, i32::MAX as u32) as i32
        });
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

fn verify_peer(stream: &UnixStream) -> io::Result<()> {
    let uid = peer_uid(stream)?;
    // SAFETY: geteuid takes no arguments and returns the effective security identity.
    if uid == unsafe { libc::geteuid() } {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "daemon peer belongs to a different user",
        ))
    }
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> io::Result<libc::uid_t> {
    let mut credential: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of_val(&credential) as libc::socklen_t;
    // SAFETY: the socket is live and the credential buffer has the supplied writable size.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credential as *mut libc::ucred).cast(),
            &mut size,
        )
    };
    if result == 0 {
        Ok(credential.uid)
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "linux"))]
fn peer_uid(stream: &UnixStream) -> io::Result<libc::uid_t> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: the live socket is connected and both output pointers are valid.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0 {
        Ok(uid)
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn spawn_detached(command: &mut Command, _: bool) -> io::Result<Child> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and only acts on the child.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() >= 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
    command.spawn()
}

pub(crate) fn lifecycle(_: bool) -> io::Result<crate::protocol::Lifecycle> {
    Ok(crate::protocol::Lifecycle::Independent)
}
