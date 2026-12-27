use super::{Environment, JOURNAL, META, Result, WORKSPACE, document, fault};
use loom_core::{EnvIdentity, ErrorCode, LoomError, OldPath, Relocation, relocation};
use sha2::{Digest, Sha256};
use std::{
    fs::{DirBuilder, File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const LOCK: &str = ".lock";

pub fn resolve_root(explicit: Option<&Path>) -> Result<PathBuf> {
    let path = if let Some(path) = explicit {
        path.to_owned()
    } else if let Some(path) = std::env::var_os("LOOMTERM_ROOT") {
        PathBuf::from(path)
    } else {
        dirs::data_local_dir()
            .ok_or_else(|| fault("no_data_directory"))?
            .join("Loomterm-v1")
    };
    check_absolute(&path)?;
    Ok(path)
}

fn check_absolute(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.parent().is_none() {
        return Err(fault("invalid_data_root"));
    }
    Ok(())
}

fn access(error: io::Error) -> LoomError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        LoomError::new(ErrorCode::AccessDenied, "data_root_denied")
    } else {
        fault("data_root_unavailable")
    }
}

pub(super) fn exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(access(e)),
    }
}

/// Resolve aliases before choosing an endpoint or either lock. Rust implements
/// canonicalize using GetFinalPathNameByHandleW on Windows and realpath on Unix.
pub(super) fn locate(root: &Path, create: bool) -> Result<Option<PathBuf>> {
    check_absolute(root)?;
    if !exists(root)? {
        if !create {
            return Ok(None);
        }
        let mut create = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            create.mode(0o700);
        }
        create.recursive(true).create(root).map_err(access)?;
    }
    let root = root.canonicalize().map_err(access)?;
    check_absolute(&root)?;
    let md = root.metadata().map_err(access)?;
    if !md.is_dir() || root.to_str().is_none() {
        return Err(fault("invalid_data_root"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments or memory effects.
        if md.uid() != unsafe { libc::geteuid() } || md.mode() & 0o022 != 0 {
            return Err(LoomError::new(ErrorCode::AccessDenied, "unsafe_data_root"));
        }
    }
    // v0.0.1 isolated root, daemon root, and direct settings roots. Do
    // this before touching even the startup lock or the provider lock.
    for marker in [
        "data/Loomterm",
        "config/Loomterm",
        "cache/Loomterm",
        "daemon",
        "instance.lock",
        "control.sock",
        "settings.json",
        "sessions.json",
    ] {
        if exists(&root.join(marker))? {
            return Err(fault("legacy_data_root"));
        }
    }
    if exists(&root.join(WORKSPACE))? && !exists(&root.join(META))? && !exists(&root.join(JOURNAL))?
    {
        return Err(fault("unidentified_workspace"));
    }
    Ok(Some(root))
}

#[cfg(windows)]
fn fingerprint(file: &File) -> Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle and info is writable for the whole call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(fault("file_identity_unavailable"));
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}

#[cfg(unix)]
fn fingerprint(file: &File) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let md = file.metadata().map_err(access)?;
    Ok((md.dev(), md.ino()))
}

fn directory_id(path: &Path) -> Result<(u64, u64)> {
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS);
    }
    fingerprint(&options.read(true).open(path).map_err(access)?)
}

pub(super) fn identity(root: &Path, env_id: String) -> Result<EnvIdentity> {
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    Ok(EnvIdentity {
        env_id,
        path_hash: hash[..16].try_into().unwrap(),
        volume_fingerprint: directory_id(root)?.0.to_string(),
        last_known_path: root.to_owned(),
    })
}

/// The UUID uses its 16 RFC bytes. The 12-byte digest prefix is 24 hex digits.
pub fn endpoint(env: &EnvIdentity) -> String {
    let mut hash = Sha256::new();
    match Uuid::parse_str(&env.env_id) {
        Ok(uuid) => hash.update(uuid.as_bytes()),
        Err(_) => hash.update(env.env_id.as_bytes()),
    }
    hash.update(env.path_hash);
    let digest = format!("{:x}", hash.finalize());
    format!("loomterm-v1-{}", &digest[..24])
}

pub(super) fn movement(saved: &EnvIdentity, root: &Path) -> Result<Relocation> {
    let old = &saved.last_known_path;
    check_absolute(old)?;
    if root == old {
        return Ok(Relocation::Unchanged);
    }
    let evidence = match old.canonicalize() {
        Ok(other) if directory_id(&other)? == directory_id(root)? => return Ok(Relocation::Moved),
        Ok(other) => match document::<Environment>(&other, META) {
            Ok(Some(env))
                if env.header.env_id == saved.env_id
                    && env.value.identity.env_id == saved.env_id =>
            {
                OldPath::SameEnvironment
            }
            Ok(Some(_)) => OldPath::OtherEnvironment,
            _ => OldPath::Unknown,
        },
        // A sibling really vanished under the same reachable parent. ENOENT
        // elsewhere may mean that an entire mount is offline.
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && old.parent() == root.parent()
                && !exists(old)? =>
        {
            OldPath::Missing
        }
        Err(_) => OldPath::Unknown,
    };
    Ok(relocation(saved, root, evidence))
}

fn lock_file(path: &Path, create: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(create)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::*;
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    let file = options.open(path).map_err(access)?;
    if !file.metadata().map_err(access)?.is_file()
        || !path.symlink_metadata().map_err(access)?.is_file()
    {
        return Err(fault("invalid_lock_file"));
    }
    Ok(file)
}

pub(super) fn active(path: &Path) -> Result<bool> {
    let lock = path.join(LOCK);
    if !exists(&lock)? {
        return Ok(false);
    }
    // Probe using a shared lock and a read-only handle. No lock file is created.
    match lock_file(&lock, false)?.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(access(e)),
    }
}

pub(super) struct Writer {
    pub root: PathBuf,
    file: File,
}

impl Writer {
    pub fn acquire(root: PathBuf) -> Result<Self> {
        let file = lock_file(&root.join(LOCK), true)?;
        // A transient read-only probe holds a shared lock during inspection.
        let deadline = Instant::now() + Duration::from_millis(100);
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(LoomError::new(ErrorCode::Busy, "writer_active"));
                }
                Err(TryLockError::Error(error)) => return Err(access(error)),
            }
        }
        let writer = Self { root, file };
        writer.check()?;
        Ok(writer)
    }

    // Reject a removed root or lock replacement even when the path name
    // and copied document headers are identical.
    pub fn check(&self) -> Result<()> {
        let current =
            lock_file(&self.root.join(LOCK), false).map_err(|_| fault("writer_lock_lost"))?;
        if fingerprint(&self.file)? != fingerprint(&current)? {
            return Err(fault("writer_lock_changed"));
        }
        Ok(())
    }
}

/// Held by the launcher across discovery, spawn and the first handshake.
/// The child acquires the separate provider lock, so it never waits on its parent.
pub struct StartupGuard {
    _file: File,
}

impl StartupGuard {
    pub fn acquire(root: &Path, timeout: Duration) -> Result<Self> {
        let root = locate(root, true)?.ok_or_else(|| fault("data_root_unavailable"))?;
        let file = lock_file(&root.join(".startup.lock"), true)?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(TryLockError::WouldBlock) if start.elapsed() < timeout => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(LoomError::new(
                        ErrorCode::StartUnknown,
                        "startup_mutex_timeout",
                    ));
                }
                Err(TryLockError::Error(e)) => return Err(access(e)),
            }
        }
    }
}
