//! Prepare and verify the full backup before publishing the marker. While
//! that marker exists every restart restores the previous complete batch.
//! Removing it after successful health checks is the sole commit point.
use super::*;
use loom_platform::install;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Write,
    os::windows::fs::OpenOptionsExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

const LOCK: &str = ".loom-update.lock";
const PENDING: &str = ".loom-update.pending";
const BACKUP: &str = ".loom-previous";
fn fault(detail: &str) -> LoomError {
    LoomError::new(ErrorCode::StorageFault, detail)
}
fn classify(error: io::Error, directory: bool) -> LoomError {
    match error.raw_os_error() {
        Some(32 | 33) => LoomError::new(ErrorCode::Busy, "file_in_use"),
        Some(19) => fault("directory_not_writable"),
        _ if directory => fault("directory_not_writable"),
        _ if error.kind() == io::ErrorKind::PermissionDenied => {
            LoomError::new(ErrorCode::AccessDenied, "access_denied")
        }
        _ => fault("update_io"),
    }
}
fn file_error(e: io::Error) -> LoomError {
    classify(e, false)
}
fn dir_error(e: io::Error) -> LoomError {
    classify(e, true)
}
fn folder(path: &Path) -> Result<()> {
    if !plain(path).is_ok_and(|m| m.is_dir()) {
        return Err(fault("invalid_directory"));
    }
    Ok(())
}
fn writable(root: &Path) -> Result<()> {
    folder(root)?;
    NamedTempFile::new_in(root)
        .map_err(dir_error)?
        .close()
        .map_err(dir_error)
}

pub fn lock(root: &Path) -> Result<File> {
    writable(root)?;
    let path = root.join(LOCK);
    if path.try_exists().map_err(file_error)? && !plain(&path).is_ok_and(|m| m.is_file()) {
        return Err(invalid());
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(file_error)?;
    lock.try_lock()
        .map_err(|_| LoomError::new(ErrorCode::Busy, "update_in_progress"))?;
    Ok(lock)
}

fn inventory(m: &Manifest) -> impl Iterator<Item = &str> {
    m.files.keys().map(String::as_str).chain([MANIFEST])
}

fn preflight(root: &Path, m: &Manifest) -> Result<()> {
    writable(&root.join("bin"))?;
    for file in inventory(m) {
        let path = root.join(file);
        if !plain(&path).map_err(file_error)?.is_file() {
            return Err(invalid());
        }
        // Request write and delete rights without truncation. Denying delete
        // sharing must be detected even for a handle unrelated to Loomterm.
        File::options()
            .access_mode(0x4001_0000 /* GENERIC_WRITE | DELETE */)
            .share_mode(0)
            .open(path)
            .map_err(file_error)?;
    }
    Ok(())
}

fn publish(root: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = NamedTempFile::new_in(root).map_err(dir_error)?;
    temp.write_all(bytes).map_err(file_error)?;
    temp.as_file().sync_all().map_err(file_error)?;
    temp.persist(root.join(PENDING))
        .map_err(|e| file_error(e.error))?;
    Ok(())
}

fn copy_one(from: &Path, to: &Path, name: &str, expected: &str) -> Result<()> {
    let path = to.join(name);
    let mut temp = NamedTempFile::new_in(path.parent().unwrap()).map_err(dir_error)?;
    let mut input = File::open(from.join(name)).map_err(file_error)?;
    io::copy(&mut input, &mut temp).map_err(file_error)?;
    temp.as_file().sync_all().map_err(file_error)?;
    if digest(temp.path()).map_err(file_error)? != expected {
        return Err(invalid());
    }
    temp.persist(path).map_err(|e| file_error(e.error))?;
    Ok(())
}

fn copy_batch(from: &Path, to: &Path, m: &Manifest, hash: &str, installing: bool) -> Result<()> {
    for (index, (file, expected)) in m.files.iter().enumerate() {
        copy_one(from, to, file, expected)?;
        if cfg!(debug_assertions)
            && installing
            && std::env::var("LOOM_TEST_INTERRUPT_AFTER")
                .is_ok_and(|v| v == (index + 1).to_string())
        {
            std::process::exit(86);
        }
    }
    copy_one(from, to, MANIFEST, hash)?;
    m.verify(to)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    phase: String,
    previous: String,
    target: Version,
}
impl Journal {
    fn set(&mut self, root: &Path, phase: &str) -> Result<()> {
        self.phase = phase.to_owned();
        publish(root, &serde_json::to_vec(self).map_err(|_| invalid())?)
    }
}

fn cleanup(root: &Path, m: &Manifest) -> Result<()> {
    fs::remove_file(root.join(PENDING)).map_err(file_error)?;
    // Orphaned backup files are harmless. Only known files are removed.
    let backup = root.join(BACKUP);
    for name in inventory(m) {
        let _ = fs::remove_file(backup.join(name));
    }
    let _ = fs::remove_dir(backup.join("bin"));
    let _ = fs::remove_dir(backup);
    Ok(())
}

fn backup_dir(root: &Path) -> Result<std::path::PathBuf> {
    let previous = root.join(BACKUP);
    for dir in [&previous, &previous.join("bin")] {
        if !dir.try_exists().map_err(dir_error)? {
            fs::create_dir(dir).map_err(dir_error)?;
        }
        folder(dir)?;
    }
    Ok(previous)
}

fn restore(root: &Path) -> Result<()> {
    let mut journal: Journal =
        serde_json::from_slice(&small(&root.join(PENDING))?).map_err(|_| invalid())?;
    if !matches!(
        journal.phase.as_str(),
        "replacing" | "testing" | "restoring"
    ) {
        return Err(invalid());
    }
    let previous = root.join(BACKUP);
    folder(&previous)?;
    folder(&root.join("bin"))?;
    if digest(&previous.join(MANIFEST)).map_err(file_error)? != journal.previous {
        return Err(invalid());
    }
    let m = Manifest::installed(&previous)?;
    m.verify(&previous)?;
    journal.set(root, "restoring")?;
    copy_batch(&previous, root, &m, &journal.previous, false)?;
    cleanup(root, &m)
}

fn health(root: &Path, m: &Manifest) -> Result<()> {
    for image in m
        .files
        .keys()
        .filter(|f| f.ends_with(".exe") && f.as_str() != "OpenConsole.exe")
    {
        let mut child = Command::new(root.join(image))
            .current_dir(root)
            .arg("--loom-health")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| fault("health_start_failed"))?;
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(exit) = child.try_wait().map_err(file_error)? {
                if !exit.success() {
                    return Err(fault("health_failed"));
                }
                break;
            }
            if Instant::now() >= end {
                // This is exclusively our data-free health probe.
                child.kill().map_err(file_error)?;
                child.wait().map_err(file_error)?;
                return Err(fault("health_timeout"));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

/// Only the installed updater can request a drain. A busy return always
/// defers the replacement, including while hosts finish an explicit wait.
pub fn inspect(root: &Path, drain: bool) -> Result<Option<Value>> {
    let mut processes = install::processes(root).map_err(file_error)?;
    processes.retain(|p| p.pid != std::process::id());
    if processes.is_empty() {
        return Ok(None);
    }
    let mut hosts = Vec::new();
    let mut targets = Vec::new();
    let mut unresolved = Vec::new();
    for p in &processes {
        if matches!(
            p.image.as_str(),
            "loomterm-service.exe" | "loomterm-desktop.exe"
        ) {
            match install::coordinate(root, p.pid, false) {
                Ok(state) => {
                    targets.push(p.pid);
                    hosts.push(state);
                }
                Err(_) => unresolved.push(p.pid),
            }
        }
    }
    unresolved.retain(|pid| !hosts.iter().any(|h| h["desktop_pid"] == *pid));
    if drain && unresolved.is_empty() && hosts.iter().all(|h| h["storage_fault"] == false) {
        for (host, pid) in hosts.iter_mut().zip(targets) {
            *host = install::coordinate(root, pid, true).map_err(|_| fault("drain_unconfirmed"))?;
        }
    }
    Ok(Some(
        json!({"status":"busy","processes":processes,"hosts":hosts,"unconfirmed":unresolved}),
    ))
}

pub fn execute(root: &Path, package: Option<&Path>) -> Result<Value> {
    let _lock = lock(root)?;
    let occupants = install::processes(root).map_err(file_error)?;
    if !occupants.is_empty() {
        return Ok(json!({"status":"busy","processes":occupants}));
    }
    if root.join(PENDING).try_exists().map_err(file_error)? {
        restore(root)?;
        return Ok(json!({"status":"recovered"}));
    }
    let Some(package) = package else {
        return Ok(json!({"status":"clean"}));
    };
    let current = Manifest::installed(root)?;
    preflight(root, &current)?;
    current.verify(root)?;
    let (next, new_hash) = current.candidate(root, package)?;
    let previous = backup_dir(root)?;
    let mut journal = Journal {
        phase: String::new(),
        previous: digest(&root.join(MANIFEST)).map_err(file_error)?,
        target: next.version.clone(),
    };
    copy_batch(root, &previous, &current, &journal.previous, false)?;
    journal.set(root, "replacing")?;
    let result = copy_batch(package, root, &next, &new_hash, true).and_then(|()| {
        journal.set(root, "testing")?;
        health(root, &next)?;
        next.verify(root)
    });
    if let Err(error) = result {
        restore(root)?;
        return Ok(json!({"status":"rolled_back","detail":error.detail,"version":current.version}));
    }
    cleanup(root, &current)?;
    Ok(json!({"status":"updated","version":next.version}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preflight_distinguishes_denials_from_sharing() {
        assert_eq!(
            dir_error(io::Error::from_raw_os_error(5)).detail,
            "directory_not_writable"
        );
        assert_eq!(
            file_error(io::Error::from_raw_os_error(5)).detail,
            "access_denied"
        );
        assert_eq!(
            file_error(io::Error::from_raw_os_error(32)).detail,
            "file_in_use"
        );
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("not-a-directory");
        fs::write(&path, b"unchanged").unwrap();
        assert!(writable(&path).is_err());
        assert_eq!(fs::read(path).unwrap(), b"unchanged");
    }
}
