use super::*;
use loom_platform::{install, ipc::ProcessIdentity};
use loom_updater::{Manifest, UPDATER, digest, windows};
use std::{
    ffi::OsString,
    fs, io,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn failure(_: io::Error) -> LoomError {
    LoomError::new(ErrorCode::StorageFault, "executor_unavailable")
}

fn executor_path(root: &Path) -> Result<PathBuf> {
    let mut name = root.file_name().ok_or_else(invalid)?.to_owned();
    name.push(".loom-executor.exe");
    Ok(root.with_file_name(name))
}

fn installed(root: &Path) -> Result<()> {
    if std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(failure)?
        != root.join(UPDATER)
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn run(args: &[OsString]) -> Result<Option<Value>> {
    let root = install::root().map_err(failure)?;
    match args {
        // If interruption left an unbootable new updater, the retained
        // external executor can still restore the verified previous batch.
        [op, path] if op == "recover" => {
            let target = fs::canonicalize(path).map_err(failure)?;
            let exe = std::env::current_exe()
                .and_then(fs::canonicalize)
                .map_err(failure)?;
            if executor_path(&target)? != exe
                || !target.join(".loom-update.pending").is_file()
                || Manifest::installed(&target.join(".loom-previous"))?.files[UPDATER]
                    != digest(&exe).map_err(failure)?
            {
                return Err(invalid());
            }
            windows::execute(&target, None).map(Some)
        }
        [op, path, parent, rest @ ..] if op == "--execute" && rest.len() <= 1 => {
            let target = fs::canonicalize(path).map_err(failure)?;
            let exe = std::env::current_exe()
                .and_then(fs::canonicalize)
                .map_err(failure)?;
            if executor_path(&target)? != exe {
                return Err(invalid());
            }
            let owner: ProcessIdentity = serde_json::from_str(parent.to_str().ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            let end = Instant::now() + Duration::from_secs(5);
            while owner.is_live() {
                if Instant::now() >= end {
                    return Err(failure(io::ErrorKind::TimedOut.into()));
                }
                thread::sleep(Duration::from_millis(10));
            }
            let result = windows::execute(&target, rest.first().map(Path::new));
            // The recovery executor is retained while the marker exists.
            if matches!(target.join(".loom-update.pending").try_exists(), Ok(false)) {
                let _ = Command::new(target.join(UPDATER))
                    .arg("--reap")
                    .arg(digest(&exe).map_err(failure)?)
                    .spawn();
            }
            result.map(Some)
        }
        [op, hash] if op == "--reap" => {
            installed(&root)?;
            let helper = executor_path(&root)?;
            for _ in 0..100 {
                if root
                    .join(".loom-update.pending")
                    .try_exists()
                    .map_err(failure)?
                    || !helper.try_exists().map_err(failure)?
                    || hash.to_str().is_none()
                    || digest(&helper).ok().as_deref() != hash.to_str()
                {
                    break;
                }
                if fs::remove_file(&helper).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Ok(None)
        }
        [op] if op == "recover" => launch(&root, None, false),
        [op, path, rest @ ..]
            if op == "apply" && (rest.is_empty() || rest.len() == 1 && rest[0] == "--drain") =>
        {
            let package = fs::canonicalize(path)
                .map_err(|_| LoomError::new(ErrorCode::Conflict, "invalid_package"))?;
            launch(&root, Some(&package), !rest.is_empty())
        }
        _ => Err(invalid()),
    }
}

fn launch(root: &Path, package: Option<&Path>, drain: bool) -> Result<Option<Value>> {
    installed(root)?;
    let _guard = windows::lock(root)?;
    let pending = root
        .join(".loom-update.pending")
        .try_exists()
        .map_err(failure)?;
    if let Some(dir) = package
        && !pending
    {
        if dir.starts_with(root) {
            return Err(invalid());
        }
        // Reject invalid candidates before requesting any lifecycle changes.
        Manifest::installed(root)?.candidate(root, dir)?;
    }
    if let Some(busy) = windows::inspect(root, drain && !pending)? {
        return Ok(Some(busy));
    }
    let source = root.join(UPDATER);
    let path = executor_path(root)?;
    let hash = digest(&source).map_err(failure)?;
    let expected = if pending {
        Manifest::installed(&root.join(".loom-previous"))?
    } else {
        Manifest::installed(root)?
    };
    let trusted = &expected.files[UPDATER];
    if !pending && hash != *trusted {
        return Err(invalid());
    }
    if !path.try_exists().map_err(failure)? {
        if hash != *trusted {
            return Err(invalid());
        }
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?).map_err(failure)?;
        io::copy(&mut fs::File::open(source).map_err(failure)?, &mut temp).map_err(failure)?;
        temp.as_file().sync_all().map_err(failure)?;
        temp.persist_noclobber(&path)
            .map_err(|e| failure(e.error))?;
    }
    if digest(&path).map_err(failure)? != *trusted {
        return Err(invalid());
    }
    let owner = ProcessIdentity::current().map_err(failure)?;
    let mut worker = Command::new(&path);
    worker
        .arg("--execute")
        .arg(root)
        .arg(serde_json::to_string(&owner).map_err(|_| invalid())?);
    if let Some(package) = package {
        worker.arg(package);
    }
    // The worker inherits the output pipes. EOF and the final JSON report,
    // rather than the launcher's exit code, mark completion of the batch.
    // This parent must exit for self-update. The executor owns completion.
    let _child = worker.spawn().map_err(failure)?;
    Ok(None)
}
