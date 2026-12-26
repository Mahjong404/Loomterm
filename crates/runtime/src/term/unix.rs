use std::{
    collections::HashMap,
    ffi::{CStr, CString},
    fs::File,
    io::{self, ErrorKind, Read},
    mem::{ManuallyDrop, MaybeUninit},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::{Child, Command},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{OnResize, WindowSize},
    tty::{ChildEvent, EventedPty, EventedReadWrite, ToWinsize},
};
use polling::{Event, PollMode, Poller};
use rustix_openpty::{
    openpty,
    rustix::termios::{self, InputModes, OptionalActions},
};
use signal_hook::{
    SigId,
    consts::SIGCHLD,
    low_level::{pipe, unregister},
};

/// The keys alacritty's event loop reads pty readiness by.
const READ_WRITE: usize = 0;
const CHILD: usize = 1;

/// A program on a pseudo-terminal, started here so a failed `chdir` fails the start.
pub(crate) struct Pty {
    child: Child,
    file: ManuallyDrop<File>,
    signals: UnixStream,
    sig: SigId,
}

pub(super) struct TapMaster(pub(super) Arc<Mutex<Option<File>>>);

impl Drop for TapMaster {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

impl Pty {
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// A copy of the master, which reads the foreground and, in tests, the modes.
    pub fn master(&self) -> io::Result<File> {
        self.file.try_clone()
    }
}

/// `master`'s foreground group; none once none holds the terminal.
pub(super) fn foreground(master: &File) -> io::Result<Option<i32>> {
    match unsafe { libc::tcgetpgrp(master.as_raw_fd()) } {
        -1 => Err(io::Error::last_os_error()),
        0 => Ok(None),
        group => Ok(Some(group)),
    }
}

mod process;
#[cfg(target_os = "linux")]
pub use process::installed;
#[cfg(target_os = "macos")]
pub use process::parent;
#[cfg(target_os = "macos")]
pub use process::procargs;
pub use process::{args, inner, launch, lone, name, owner, path};

/// Starts `program`, or the login shell, in `cwd` on a new pty of `size`.
pub(crate) fn spawn(
    program: Option<&(String, Vec<String>)>,
    cwd: &Path,
    env: &HashMap<String, String>,
    size: WindowSize,
) -> io::Result<Pty> {
    let pair = openpty(None, Some(&size.to_winsize()))?;
    let (master, slave) = (pair.controller, pair.user);
    let mut modes = termios::tcgetattr(&master)?;
    modes.input_modes.set(InputModes::IUTF8, true);
    termios::tcsetattr(&master, OptionalActions::Now, &modes)?;
    let user = User::find()?;
    let mut command = match program {
        Some((program, args)) => {
            let mut command = Command::new(program);
            command.args(args);
            command
        }
        None => login_shell(&user),
    };
    command.stdin(slave.try_clone()?);
    command.stderr(slave.try_clone()?);
    command.stdout(slave.try_clone()?);
    command.env("USER", &user.name).env("HOME", &user.home);
    command.envs(env);
    command.env_remove("XDG_ACTIVATION_TOKEN");
    command.env_remove("DESKTOP_STARTUP_ID");
    let folder = CString::new(cwd.as_os_str().as_bytes())?;
    let (master_fd, slave_fd) = (master.as_raw_fd(), slave.as_raw_fd());
    // SAFETY: the hook calls only async-signal-safe libc functions.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 || libc::chdir(folder.as_ptr()) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            libc::close(slave_fd);
            libc::close(master_fd);
            for signal in [
                libc::SIGCHLD,
                libc::SIGHUP,
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGTERM,
                libc::SIGALRM,
            ] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    let (sender, signals) = UnixStream::pair()?;
    signals.set_nonblocking(true)?;
    let flags = unsafe { libc::fcntl(master_fd, libc::F_GETFL, 0) };
    if flags == -1
        || unsafe { libc::fcntl(master_fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1
    {
        return Err(io::Error::last_os_error());
    }
    let sig = pipe::register(SIGCHLD, sender)?;
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            unregister(sig);
            return Err(error);
        }
    };
    drop(slave);
    Ok(Pty {
        child,
        file: ManuallyDrop::new(File::from(master)),
        signals,
        sig,
    })
}

/// The user's login shell: SHELL, else the password entry's.
pub(crate) fn login_shell_path() -> io::Result<String> {
    Ok(User::find()?.shell)
}

/// macOS runs the shell through `login` so it is a login shell on a tty, as Terminal does.
#[cfg(target_os = "macos")]
fn login_shell(user: &User) -> Command {
    let name = user.shell.rsplit('/').next().unwrap_or(&user.shell);
    let hush = Path::new(&user.home).join(".hushlogin").exists();
    let mut command = Command::new("/usr/bin/login");
    command.args([
        if hush { "-qflp" } else { "-flp" },
        &user.name,
        "/bin/zsh",
        "-fc",
        &format!("exec -a -{name} {}", user.shell),
    ]);
    command
}

#[cfg(not(target_os = "macos"))]
fn login_shell(user: &User) -> Command {
    Command::new(&user.shell)
}

struct User {
    name: String,
    home: String,
    shell: String,
}

impl User {
    /// USER, HOME and SHELL, each from the password entry when the variable is unset.
    fn find() -> io::Result<Self> {
        let entry = || -> io::Result<(String, String, String)> {
            let mut buffer = vec![0 as libc::c_char; 4096];
            let mut entry = MaybeUninit::<libc::passwd>::uninit();
            let mut found = std::ptr::null_mut();
            let status = unsafe {
                libc::getpwuid_r(
                    libc::getuid(),
                    entry.as_mut_ptr(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut found,
                )
            };
            if status != 0 || found.is_null() {
                return Err(io::Error::other("pty: no password entry for this user"));
            }
            let entry = unsafe { entry.assume_init() };
            let text = |field: *const libc::c_char| {
                unsafe { CStr::from_ptr(field) }
                    .to_string_lossy()
                    .into_owned()
            };
            Ok((
                text(entry.pw_name),
                text(entry.pw_dir),
                text(entry.pw_shell),
            ))
        };
        let (name, home, shell) = match (
            std::env::var("USER"),
            std::env::var("HOME"),
            std::env::var("SHELL"),
        ) {
            (Ok(name), Ok(home), Ok(shell)) => (name, home, shell),
            (name, home, shell) => {
                let (pw_name, pw_home, pw_shell) = entry()?;
                (
                    name.unwrap_or(pw_name),
                    home.unwrap_or(pw_home),
                    shell.unwrap_or(pw_shell),
                )
            }
        };
        Ok(Self { name, home, shell })
    }
}

impl EventedReadWrite for Pty {
    type Reader = File;
    type Writer = File;

    unsafe fn register(
        &mut self,
        poll: &Arc<Poller>,
        mut interest: Event,
        mode: PollMode,
    ) -> io::Result<()> {
        interest.key = READ_WRITE;
        unsafe {
            poll.add_with_mode(&*self.file, interest, mode)?;
            poll.add_with_mode(&self.signals, Event::readable(CHILD), PollMode::Level)
        }
    }

    fn reregister(
        &mut self,
        poll: &Arc<Poller>,
        mut interest: Event,
        mode: PollMode,
    ) -> io::Result<()> {
        interest.key = READ_WRITE;
        poll.modify_with_mode(&*self.file, interest, mode)?;
        poll.modify_with_mode(&self.signals, Event::readable(CHILD), PollMode::Level)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        poll.delete(&*self.file)?;
        poll.delete(&self.signals)
    }

    fn reader(&mut self) -> &mut File {
        &mut self.file
    }

    fn writer(&mut self) -> &mut File {
        &mut self.file
    }
}

impl EventedPty for Pty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        let mut byte = [0u8; 1];
        if let Err(error) = self.signals.read(&mut byte) {
            if error.kind() != ErrorKind::WouldBlock {
                log::error!("pty {}: the SIGCHLD pipe failed: {error}", self.id());
            }
            return None;
        }
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(status) => Some(ChildEvent::Exited(status)),
            Err(error) => {
                log::error!(
                    "pty {}: cannot read the program's state: {error}",
                    self.id()
                );
                None
            }
        }
    }
}

impl OnResize for Pty {
    fn on_resize(&mut self, size: WindowSize) {
        if let Err(error) = self.resize_checked(size) {
            log::error!("pty {}: resize failed: {error}", self.id());
        }
    }

    fn resize_checked(&mut self, size: WindowSize) -> io::Result<()> {
        let winsize = size.to_winsize();
        // SAFETY: self owns the PTY master and winsize lives through ioctl.
        if unsafe { libc::ioctl(self.file.as_raw_fd(), libc::TIOCSWINSZ, &winsize) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unregister(self.sig);
        let running = matches!(self.child.try_wait(), Ok(None));
        let pid = self.child.id() as libc::pid_t;
        if running {
            if let Ok(Some(group)) = foreground(&self.file)
                && group != pid
            {
                unsafe { libc::kill(-group, libc::SIGHUP) };
            }
            // The child started a new session and process group in pre_exec.
            unsafe { libc::kill(-pid, libc::SIGHUP) };
        }
        // The tap has already closed the inspection copy of the master.
        unsafe { ManuallyDrop::drop(&mut self.file) };
        if running {
            let grace = Instant::now() + Duration::from_millis(250);
            while matches!(self.child.try_wait(), Ok(None)) {
                if Instant::now() >= grace {
                    // Fall back to the child handle if it no longer leads the original group.
                    unsafe { libc::kill(-pid, libc::SIGKILL) };
                    let _ = self.child.kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        match self.child.wait() {
            Ok(status) => log::info!("pty {}: hung up, {status}", self.id()),
            Err(error) => log::error!("pty {}: cannot reap the program: {error}", self.id()),
        }
    }
}
