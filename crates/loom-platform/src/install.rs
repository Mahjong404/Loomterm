//! Windows install-wide admission and graceful update coordination.
//! The install lock protects the launch decision. Already admitted processes
//! still require a fresh process scan and exclusive file checks before commit.
use crate::ipc::{self, Connection, Endpoint, Origin, Peer};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, TryLockError},
    io::{self, Read, Write},
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

const IMAGES: [&str; 7] = [
    "loomterm-desktop.exe",
    "loomterm-service.exe",
    "loomterm-handoff.exe",
    "loomterm-updater.exe",
    "OpenConsole.exe",
    "loomterm.exe",
    "ltm.exe",
];
const CLIENTS: [&str; 3] = ["loomterm.exe", "ltm.exe", "loomterm-cli.exe"];
const MANIFEST: &str = "loom-install.json";
const LOCK: &str = ".loom-update.lock";
const PENDING: &str = ".loom-update.pending";

fn is_client(image: &str) -> bool {
    CLIENTS.iter().any(|name| name.eq_ignore_ascii_case(image))
}

pub fn root() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let dir = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let in_bin = dir
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"));
    if in_bin
        && exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_client)
    {
        return dir
            .parent()
            .map(Path::to_owned)
            .ok_or(io::ErrorKind::InvalidInput.into());
    }
    Ok(dir.to_owned())
}

pub fn admit() -> io::Result<()> {
    check_admission(&root()?)
}

fn check_admission(dir: &Path) -> io::Result<()> {
    // Don't create a lock on read-only starts. A missing lock is safe before
    // the first update: the updater must lock *before* checking occupants.
    let lock = match File::open(dir.join(LOCK)) {
        Ok(lock) => {
            match lock.try_lock_shared() {
                Ok(()) => (),
                Err(TryLockError::WouldBlock) => return Err(io::ErrorKind::WouldBlock.into()),
                Err(TryLockError::Error(e)) => return Err(e),
            }
            Some(lock)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if dir.join(PENDING).try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "update_recovery_pending",
        ));
    }
    drop(lock);
    Ok(())
}

#[derive(Serialize, Debug)]
pub struct Occupant {
    pub pid: u32,
    pub image: String,
}

/// A snapshot hit by filename is only a candidate. The actual process handle
/// must identify an image in this installation. Other users, exited PIDs and
/// inaccessible processes never count as confirmed work. Unresolved file
/// sharing or ACL failures are checked independently at replacement time.
pub fn processes(root: &Path) -> io::Result<Vec<Occupant>> {
    let root = root.canonicalize()?;
    // SAFETY: CreateToolhelp32Snapshot returns an owned handle or INVALID_HANDLE_VALUE.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: no other owner uses or closes this snapshot.
    let _owner = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut result = Vec::new();
    // SAFETY: the snapshot and writable output slot both outlive enumeration.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
    while more != 0 {
        let end = entry
            .szExeFile
            .iter()
            .position(|u| *u == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        if let Some(&image) = IMAGES.iter().find(|n| n.eq_ignore_ascii_case(&name)) {
            let pid = entry.th32ProcessID;
            let dir = if is_client(image) {
                root.join("bin")
            } else {
                root.clone()
            };
            if ipc::installed_process(pid, &dir, image) {
                result.push(Occupant {
                    pid,
                    image: image.into(),
                });
            }
        }
        // SAFETY: same initialized record and live snapshot as the first call.
        more = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error);
    }
    Ok(result)
}

fn endpoint(root: &Path, pid: u32) -> io::Result<Endpoint> {
    let mut hash = Sha256::new();
    hash.update(b"loomterm-install-control-v1");
    hash.update(pid.to_le_bytes());
    hash.update(root.canonicalize()?.as_os_str().as_encoded_bytes());
    let digest = format!("{:x}", hash.finalize());
    Endpoint::new(&format!("loomterm-v1-{}", &digest[..24]))
}

const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REPLY: usize = 4096;

/// Called from the installed updater, before the external executor takes over.
/// No command strings, terminal IDs or arbitrary RPCs cross this connection.
pub fn coordinate(root: &Path, pid: u32, drain: bool) -> io::Result<Value> {
    let mut conn = endpoint(root, pid)?.connect(Instant::now() + TIMEOUT)?;
    if !conn.is_install_target(root, pid) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    conn.write_all(&[u8::from(drain)])?;
    let mut length = [0; 2];
    conn.read_exact(&mut length)?;
    let size = usize::from(u16::from_le_bytes(length));
    if size == 0 || size > MAX_REPLY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; size];
    conn.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

pub struct UpdateRequest {
    peer: Peer,
    drain: bool,
    deadline: Instant,
    reply: mpsc::SyncSender<Value>,
}

impl UpdateRequest {
    /// The Host checks every live origin on its authority thread, immediately
    /// before admitting Status or StopWait. Uncertain Job membership denies both.
    pub fn authorized<'a>(&self, origins: impl Iterator<Item = &'a Origin>) -> bool {
        Instant::now() < self.deadline && self.peer.outside_origins(origins)
    }

    pub fn drain(&self) -> bool {
        self.drain
    }

    pub fn finish(self, result: Value) {
        let _ = self.reply.try_send(result);
    }
}

fn exchange(
    root: &Path,
    mut conn: Connection,
    tx: &mpsc::SyncSender<UpdateRequest>,
) -> io::Result<()> {
    let deadline = Instant::now() + TIMEOUT;
    conn.set_deadline(deadline);
    let peer = conn
        .take_updater(root)
        .ok_or(io::ErrorKind::PermissionDenied)?;
    let mut op = [0];
    conn.read_exact(&mut op)?;
    if op[0] > 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (reply, result) = mpsc::sync_channel(1);
    tx.try_send(UpdateRequest {
        peer,
        drain: op[0] == 1,
        deadline,
        reply,
    })
    .map_err(|_| io::ErrorKind::WouldBlock)?;
    let value = result
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| io::ErrorKind::PermissionDenied)?;
    let body = serde_json::to_vec(&value).map_err(io::Error::other)?;
    if body.len() > MAX_REPLY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    conn.write_all(&(body.len() as u16).to_le_bytes())?;
    conn.write_all(&body)?;
    conn.finish_response()
}

pub struct UpdateListener {
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    requests: mpsc::Receiver<UpdateRequest>,
}

impl UpdateListener {
    pub fn start() -> io::Result<Option<Self>> {
        let dir = root()?;
        if !dir.join(MANIFEST).try_exists()? {
            return Ok(None);
        }
        let mut server = endpoint(&dir, std::process::id())?.bind()?;
        let (tx, requests) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::Builder::new()
            .name("install-control".into())
            .spawn(move || {
                while !stopped.load(Ordering::Acquire) {
                    match server.accept(Instant::now() + Duration::from_millis(250)) {
                        Ok(Some(conn)) => {
                            let _ = exchange(&dir, conn, &tx);
                        }
                        Ok(None) => (),
                        Err(error) => {
                            eprintln!("Install control listener failed: {error}");
                            break;
                        }
                    }
                }
            })?;
        Ok(Some(Self {
            stop,
            thread: Some(thread),
            requests,
        }))
    }

    pub fn poll(&self) -> Option<UpdateRequest> {
        self.requests.try_recv().ok()
    }
}

impl Drop for UpdateListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_observes_exclusive_lock_and_persistent_pending_marker() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        check_admission(root).unwrap();
        assert_eq!(root.read_dir().unwrap().count(), 0);
        std::fs::write(root.join(MANIFEST), "{}").unwrap();
        check_admission(root).unwrap();
        assert!(!root.join(LOCK).exists());
        let lock = File::create(root.join(LOCK)).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(
            check_admission(root).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        std::fs::write(root.join(PENDING), "replacing").unwrap();
        drop(lock);
        assert_eq!(
            check_admission(root).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        std::fs::remove_file(root.join(PENDING)).unwrap();
        check_admission(root).unwrap();
    }
}
