use std::io;

use super::super::ProcessIdentity;

pub(crate) struct Process {
    pid: u32,
    sid: u32,
}

impl Process {
    pub(crate) fn matches_image(&self, install: &std::path::Path, names: &[&str]) -> bool {
        #[cfg(target_os = "linux")]
        let actual = std::fs::read_link(format!("/proc/{}/exe", self.pid));
        #[cfg(target_os = "macos")]
        let actual = {
            use std::os::unix::ffi::OsStrExt;
            let mut buffer = [0u8; 4096];
            // SAFETY: proc_pidpath writes at most the supplied buffer size.
            let n = unsafe {
                libc::proc_pidpath(
                    self.pid as i32,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                )
            };
            if n <= 0 || n as usize > buffer.len() {
                return false;
            }
            std::fs::canonicalize(std::ffi::OsStr::from_bytes(&buffer[..n as usize]))
        };
        actual.is_ok_and(|path| {
            names.iter().any(|name| {
                install
                    .join(name)
                    .canonicalize()
                    .is_ok_and(|expected| expected == path)
            })
        })
    }

    pub(crate) fn open(pid: u32) -> io::Result<Self> {
        Ok(Self {
            pid,
            sid: session(pid)?,
        })
    }

    pub(crate) fn identity(&self) -> io::Result<ProcessIdentity> {
        if self.sid != session(self.pid)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        identify(self.pid)
    }
}

fn session(pid: u32) -> io::Result<u32> {
    let pid = i32::try_from(pid).map_err(|_| io::ErrorKind::InvalidInput)?;
    if pid == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: a positive PID never selects the querying process implicitly.
    let sid = unsafe { libc::getsid(pid) };
    if sid <= 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(sid as u32)
}

pub(crate) fn identify(pid: u32) -> io::Result<ProcessIdentity> {
    info(pid).map(|(identity, _)| identity)
}

pub(crate) fn parent(pid: u32) -> io::Result<u32> {
    info(pid).map(|(_, parent)| parent)
}

#[cfg(target_os = "linux")]
fn info(pid: u32) -> io::Result<(ProcessIdentity, u32)> {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::MetadataExt};

    let file = fs::File::open(format!("/proc/{pid}/stat"))?;
    // SAFETY: geteuid reads the effective UID of the current process.
    if file.metadata()?.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let stat = io::read_to_string(file)?;
    // comm can contain whitespace and closing parentheses. Fields 3, 4
    // and 22 after the last ')' hold the state, parent PID and start tick.
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let (_, fields) = stat.rsplit_once(')').ok_or_else(invalid)?;
    let mut fields = fields.split_ascii_whitespace();
    if matches!(fields.next(), None | Some("Z" | "X" | "x")) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let parent = fields
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)?;
    let ticks = fields
        .nth(17)
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(invalid)?;
    let boot = fs::read("/proc/sys/kernel/random/boot_id")?;
    if boot.is_empty() {
        return Err(invalid());
    }
    let digest = Sha256::new()
        .chain_update(boot)
        .chain_update(ticks.to_le_bytes())
        .finalize();
    let started = u64::from_le_bytes(digest[..8].try_into().unwrap());
    Ok((ProcessIdentity { pid, started }, parent))
}

#[cfg(target_os = "macos")]
fn info(pid: u32) -> io::Result<(ProcessIdentity, u32)> {
    use std::mem::MaybeUninit;
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: proc_pidinfo receives a buffer of exactly the advertised
    // size and flavor. Only a full record may be read.
    let info = unsafe {
        if libc::proc_pidinfo(
            i32::try_from(pid).map_err(|_| io::ErrorKind::InvalidInput)?,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        info.assume_init()
    };
    // SAFETY: geteuid reads the current effective UID.
    if info.pbi_uid != unsafe { libc::geteuid() }
        || info.pbi_pid != pid
        || info.pbi_status == libc::SZOMB
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let started = info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec;
    Ok((ProcessIdentity { pid, started }, info.pbi_ppid))
}

/// Membership in a session created by the PTY child before exec. An
/// external session change erases positive membership, never grants Owner.
pub struct Origin(Option<ProcessIdentity>);

impl Origin {
    pub fn new() -> io::Result<Self> {
        Ok(Self(None))
    }

    pub fn attach_session(&mut self, pid: u32) -> io::Result<()> {
        if self.0.is_some() || session(pid)? != pid {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.0 = Some(identify(pid)?);
        Ok(())
    }

    pub(crate) fn contains(&self, process: &Process) -> io::Result<bool> {
        let leader = self.0.ok_or(io::ErrorKind::InvalidData)?;
        if process.sid != leader.pid {
            return Ok(false);
        }
        if !leader.is_live() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(true)
    }
}
