//! The lock serializes participating writers. Editors ignore it for policy,
//! so check the observed bytes again immediately before the rename.
use super::{
    Result, fault,
    paths::{Writer, exists},
};
use loom_core::FileCommitHeader;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use uuid::Uuid;

pub(super) const JSON_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Document<T> {
    pub header: FileCommitHeader,
    pub value: T,
}

pub(super) fn next<T>(
    before: Option<&FileCommitHeader>,
    env_id: &str,
    value: T,
) -> Result<Document<T>> {
    let file_epoch = before
        .map_or(0, |h| h.file_epoch)
        .checked_add(1)
        .ok_or_else(|| fault("epoch_exhausted"))?;
    Ok(Document {
        header: FileCommitHeader {
            schema_version: 1,
            env_id: env_id.to_owned(),
            file_epoch,
            write_nonce: Uuid::new_v4().to_string(),
        },
        value,
    })
}

pub(super) fn bytes(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    if !exists(path)? {
        return Ok(None);
    }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(fault("invalid_state_file"));
    }
    let mut data = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut data))
        .map_err(|_| fault("state_read_failed"))?;
    if data.len() > limit {
        return Err(fault("state_size_limit"));
    }
    Ok(Some(data))
}

pub(super) fn decode<T: DeserializeOwned>(path: &Path, limit: usize) -> Result<Option<T>> {
    bytes(path, limit)?
        .map(|b| serde_json::from_slice(&b).map_err(|_| fault("invalid_state_json")))
        .transpose()
}

pub(super) fn document<T: DeserializeOwned>(
    root: &Path,
    name: &str,
) -> Result<Option<Document<T>>> {
    let doc: Option<Document<T>> = decode(&root.join(name), JSON_LIMIT)?;
    if let Some(doc) = &doc {
        let h = &doc.header;
        if h.schema_version != 1
            || h.file_epoch == 0
            || Uuid::parse_str(&h.env_id).is_err()
            || Uuid::parse_str(&h.write_nonce).is_err()
        {
            return Err(fault("invalid_commit_header"));
        }
    }
    Ok(doc)
}

pub(super) fn sync_dir(root: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let dir = File::open(root).map_err(|_| fault("directory_open_failed"))?;
        // SAFETY: this is a live directory descriptor. POSIX fsync avoids
        // requesting Apple F_FULLFSYNC on a directory instead of a data file.
        if unsafe { libc::fsync(dir.as_raw_fd()) } != 0 {
            return Err(fault("directory_sync_failed"));
        }
    }
    #[cfg(windows)]
    let _ = root; // File sync precedes MoveFileEx. No portable directory fsync on Windows.
    Ok(())
}

pub(super) fn remove(writer: &Writer, name: &str) -> Result<()> {
    writer.check()?;
    fs::remove_file(writer.root.join(name)).map_err(|_| fault("state_remove_failed"))?;
    sync_dir(&writer.root)
}

pub(super) fn replace(
    writer: &Writer,
    name: &str,
    data: &[u8],
    new: bool,
    check: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    let path = writer.root.join(name);
    writer.check()?;
    check(&path)?;
    let mut temp = NamedTempFile::new_in(&writer.root).map_err(|_| fault("stage_create_failed"))?;
    temp.write_all(data)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|_| fault("stage_sync_failed"))?;
    // Windows can refuse MoveFileEx while an ordinary reader holds the
    // destination open, even with FILE_SHARE_DELETE. Retry only that failure.
    // Each attempt must prove lock identity and CAS again before publishing.
    let attempts = if cfg!(windows) && !new { 21 } else { 1 };
    for attempt in 1..=attempts {
        writer.check()?;
        check(&path)?;
        let result = if new {
            temp.persist_noclobber(&path)
        } else {
            temp.persist(&path)
        };
        match result {
            Ok(_) => return sync_dir(&writer.root),
            Err(e) if attempt < attempts && matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) => {
                temp = e.file;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(_) => return Err(fault("state_commit_failed")),
        }
    }
    Err(fault("state_commit_failed"))
}

pub(super) fn commit<T: Serialize + DeserializeOwned>(
    writer: &Writer,
    name: &str,
    expected: Option<&FileCommitHeader>,
    next: &Document<T>,
) -> Result<()> {
    commit_checked(writer, name, expected, next, || Ok(()))
}

pub(super) fn commit_checked<T: Serialize + DeserializeOwned>(
    writer: &Writer,
    name: &str,
    expected: Option<&FileCommitHeader>,
    next: &Document<T>,
    check: impl Fn() -> Result<()>,
) -> Result<()> {
    let data = serde_json::to_vec(next).map_err(|_| fault("invalid_document"))?;
    if data.len() > JSON_LIMIT {
        return Err(fault("state_size_limit"));
    }
    replace(writer, name, &data, expected.is_none(), |_| {
        let disk = document::<T>(&writer.root, name)?;
        if disk.as_ref().map(|d| &d.header) != expected {
            return Err(fault("file_commit_conflict"));
        }
        check()
    })
}
