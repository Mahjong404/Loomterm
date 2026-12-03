//! A folder on another host, listed through an SSH channel of its own.

use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context as _, ensure};

use super::list::{Entry, Listing, sort};

const LISTER: &str = r#"l() { cd -- "$1" 2>/dev/null || { printf 'E\0'; return; }; for f in * .*; do case $f in .|..) continue;; esac; [ -e "$f" ] || [ -L "$f" ] || continue; if [ -d "$f" ]; then printf 'd%s\0' "$f"; else printf 'f%s\0' "$f"; fi; done; printf 'Z\0'; }"#;
const MAX_RECORD: u64 = 16 * 1024;
const MAX_LIST_BYTES: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const IO_TICK: Duration = Duration::from_millis(100);

pub struct Remote {
    pub host: String,
    reach: Vec<String>,
    channel: Mutex<Option<Channel>>,
    cancelled: AtomicBool,
}

struct Channel {
    child: Child,
    input: SyncSender<String>,
    output: Receiver<Vec<u8>>,
}

impl Remote {
    pub fn open(host: String, reach: Vec<String>) -> anyhow::Result<Self> {
        ensure!(!reach.is_empty(), "SSH Files has no destination");
        Ok(Self {
            host,
            reach,
            channel: Mutex::new(None),
            cancelled: AtomicBool::new(false),
        })
    }

    pub fn reaches(&self, host: &str, reach: &[String]) -> bool {
        self.host == host && self.reach == reach && !self.cancelled.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(super) fn list(&self, folder: &Path) -> Listing {
        let mut channel = self
            .channel
            .lock()
            .map_err(|_| "SSH Files channel failed")?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err("SSH Files connection closed".into());
        }
        let path = folder.to_str().ok_or("SSH Files directory is not UTF-8")?;
        if !path.starts_with('/') || path.len() > 4096 {
            return Err("SSH Files directory is not an absolute POSIX path".into());
        }
        let timeout = if channel.is_none() {
            *channel = Some(Channel::open(&self.reach).map_err(|error| format!("{error:#}"))?);
            Duration::from_secs(12)
        } else {
            Duration::from_secs(3)
        };
        let result = channel.as_mut().expect("opened SSH Files channel").list(
            path,
            timeout,
            &self.cancelled,
        );
        match result {
            Ok(listing) => listing,
            Err(reason) => {
                channel.take();
                self.cancel();
                Err(format!("SSH Files on {}: {reason}", self.host))
            }
        }
    }
}

impl Channel {
    fn open(reach: &[String]) -> anyhow::Result<Self> {
        let mut command = Command::new("ssh");
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            crate::git::CREATE_NO_WINDOW,
        );
        let mut child = command
            .args(["-T", "-o", "BatchMode=yes", "-o", "ClearAllForwardings=yes"])
            .args(["-o", "ControlMaster=no", "-o", "RemoteCommand=none"])
            .args(["-o", "PermitLocalCommand=no", "-o", "ForwardAgent=no"])
            .args(["-o", "ForwardX11=no", "-o", "StrictHostKeyChecking=yes"])
            .args(["-o", "UpdateHostKeys=no", "-o", "ConnectTimeout=8"])
            .args(reach)
            .arg("sh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("start SSH Files channel")?;
        let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            stop(&mut child);
            anyhow::bail!("SSH Files channel has no pipes");
        };
        let (send, receive) = mpsc::sync_channel(16);
        let reader = thread::Builder::new()
            .name("loomterm-ssh-files".into())
            .spawn(move || {
                let mut output = BufReader::new(output);
                loop {
                    let mut record = Vec::new();
                    if (&mut output)
                        .take(MAX_RECORD)
                        .read_until(0, &mut record)
                        .is_err()
                        || record.pop() != Some(0)
                        || send.send(record).is_err()
                    {
                        break;
                    }
                }
            });
        if let Err(error) = reader {
            stop(&mut child);
            return Err(error).context("start SSH Files reader");
        }
        let (commands, pending) = mpsc::sync_channel::<String>(1);
        let writer = thread::Builder::new()
            .name("loomterm-ssh-files-input".into())
            .spawn(move || {
                if writeln!(input, "{LISTER}").is_ok() {
                    while let Ok(command) = pending.recv() {
                        if writeln!(input, "{command}")
                            .and_then(|()| input.flush())
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            });
        if let Err(error) = writer {
            stop(&mut child);
            return Err(error).context("start SSH Files writer");
        }
        Ok(Self {
            child,
            input: commands,
            output: receive,
        })
    }

    fn list(
        &mut self,
        path: &str,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> Result<Listing, &'static str> {
        let quoted = format!("'{}'", path.replace('\'', r"'\''"));
        self.input
            .try_send(format!("l {quoted}"))
            .map_err(|_| "connection closed")?;
        let deadline = Instant::now() + timeout;
        let mut entries = Vec::new();
        let mut bytes = 0;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("connection cancelled");
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("directory listing timed out");
            }
            let record = match self.output.recv_timeout(remaining.min(IO_TICK)) {
                Ok(record) => record,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("connection closed"),
            };
            bytes += record.len() + 1;
            if bytes > MAX_LIST_BYTES {
                return Err("directory listing exceeds the byte limit");
            }
            match record.as_slice() {
                b"Z" => break,
                b"E" => return Ok(Err(format!("{path} does not read"))),
                [kind @ (b'd' | b'f'), name @ ..] => {
                    if entries.len() == MAX_ENTRIES {
                        return Err("directory listing exceeds the entry limit");
                    }
                    if name.is_empty() || matches!(name, b"." | b"..") || name.contains(&b'/') {
                        return Err("invalid directory entry");
                    }
                    let name =
                        std::str::from_utf8(name).map_err(|_| "directory entry is not UTF-8")?;
                    entries.push(Entry {
                        name: OsString::from(name),
                        folder: *kind == b'd',
                        modified: SystemTime::UNIX_EPOCH,
                    });
                }
                _ => return Err("invalid directory listing response"),
            }
        }
        sort(&mut entries);
        Ok(Ok(entries))
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Channel {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}
