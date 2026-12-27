use super::*;
use loom_core::LogicalRepository;
use std::{
    fs,
    io::Read,
    path::Component,
    process::{Command, Stdio},
};

const MAX_ROWS: usize = 256;
const MAX_BYTES: usize = 96 * 1024;

pub(super) fn run(key: Query, host: &str, cancelled: &dyn Fn() -> bool) -> Output {
    match key {
        Query::Repo(path) => {
            Output::Repo(repository(&path, host, cancelled).unwrap_or(RepositoryProbe::Unavailable))
        }
        Query::Files(path, root, _) => {
            Output::Panel(files(&path, &root, cancelled).unwrap_or_else(
                || json!({"error":if cancelled() {"timeout"} else {"directory_unavailable"}}),
            ))
        }
        Query::Git(path, _) => Output::Panel(status(&path, cancelled).unwrap_or_else(
            || json!({"error":if cancelled() {"timeout"} else {"git_unavailable"}}),
        )),
    }
}

// Reject UNC, mapped drives and traversal before touching disk. Inspect each
// component without following links, including Windows directory junctions.
fn local(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.as_os_str().len() > 4096 {
        return None;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        use windows_sys::Win32::{
            Storage::FileSystem::GetDriveTypeW,
            System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
        };
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return None;
        };
        let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
            return None;
        };
        let root = [u16::from(letter), 58, 92, 0];
        // SAFETY: NUL-terminated UTF-16 drive root.
        if !matches!(
            unsafe { GetDriveTypeW(root.as_ptr()) },
            DRIVE_FIXED | DRIVE_RAMDISK | DRIVE_REMOVABLE
        ) {
            return None;
        }
    }
    #[cfg(unix)]
    if path.to_str()?.starts_with("//")
        || ["/net", "/Network", "/Volumes"]
            .iter()
            .any(|base| path.starts_with(base))
    {
        return None;
    }
    let mut here = PathBuf::new();
    for component in path.components() {
        here.push(component);
        match component {
            Component::ParentDir => return None,
            Component::Normal(_) => {
                let meta = fs::symlink_metadata(&here).ok()?;
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                        return None;
                    }
                }
                #[cfg(unix)]
                if meta.is_symlink() && !matches!(here.to_str()?, "/tmp" | "/var" | "/etc") {
                    return None;
                }
            }
            _ => {}
        }
    }
    path.canonicalize().ok()
}

fn files(path: &Path, root: &Path, cancelled: &dyn Fn() -> bool) -> Option<Value> {
    if !path.starts_with(root) || !local(path)?.starts_with(local(root)?) {
        return None;
    }
    let mut entries = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for item in fs::read_dir(path).ok()? {
        if cancelled() {
            return None;
        }
        let item = item.ok()?;
        let name = item.file_name().into_string().ok()?;
        bytes += name.len();
        if entries.len() >= MAX_ROWS || bytes > MAX_BYTES / 2 {
            truncated = true;
            break;
        }
        entries.push((!item.file_type().ok()?.is_dir(), name));
    }
    entries.sort_unstable();
    let entries = entries
        .into_iter()
        .map(|(file, name)| json!({"directory":!file,"name":name}))
        .collect::<Vec<_>>();
    Some(json!({"entries":entries,"truncated":truncated}))
}

fn git(path: &Path, args: &[&str], cancelled: &dyn Fn() -> bool) -> Option<(i32, String)> {
    if cancelled() {
        return None;
    }
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(name);
        }
    }
    let mut child = cmd
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .args([
            "--no-optional-locks",
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=",
            "-C",
        ])
        .arg(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let reader = child.stdout.take()?;
    let Ok(output) = thread::Builder::new()
        .name("git-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            reader
                .take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            String::from_utf8(bytes).ok()
        })
    else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code()?,
            Ok(None) if !cancelled() => thread::sleep(Duration::from_millis(8)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let result = output.join().ok()??;
    (result.len() <= MAX_BYTES).then_some((code, result))
}

fn has_repository(path: &Path) -> Option<bool> {
    local(path)?;
    for parent in path.ancestors() {
        let dot = parent.join(".git");
        match fs::symlink_metadata(&dot) {
            Ok(meta) => {
                local(&dot)?;
                if meta.is_file() {
                    let mut text = String::new();
                    fs::File::open(&dot)
                        .ok()?
                        .take(4097)
                        .read_to_string(&mut text)
                        .ok()?;
                    let target = text.trim().strip_prefix("gitdir: ")?;
                    local(&parent.join(target))?;
                } else if !meta.is_dir() {
                    return None;
                } else {
                    // A directory named .git is not necessarily a repository.
                    // Match Git discovery without spawning it for ordinary folders.
                    let head = dot.join("HEAD");
                    if !head.try_exists().ok()? {
                        continue;
                    }
                    local(&head)?;
                }
                return Some(true);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    Some(false)
}

fn repository(path: &Path, host: &str, cancelled: &dyn Fn() -> bool) -> Option<RepositoryProbe> {
    if !has_repository(path)? {
        return Some(RepositoryProbe::Unassociated);
    }
    let (0, common) = git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        cancelled,
    )?
    else {
        return None;
    };
    let common = local(Path::new(common.trim_end()))?;
    let (0 | 1, remotes) = git(
        path,
        &[
            "config",
            "--local",
            "--no-includes",
            "-z",
            "--get-regexp",
            r"^remote\..*\.url$",
        ],
        cancelled,
    )?
    else {
        return None;
    };
    let remotes = remotes
        .split_terminator('\0')
        .map(|record| {
            let (name, url) = record.split_once('\n')?;
            Some((name.strip_prefix("remote.")?.strip_suffix(".url")?, url))
        })
        .collect::<Option<Vec<_>>>()?;
    LogicalRepository::resolve(remotes, host, common).map(RepositoryProbe::Found)
}

fn status(path: &Path, cancelled: &dyn Fn() -> bool) -> Option<Value> {
    if !has_repository(path)? {
        return Some(json!({"unassociated":true,"changes":[]}));
    }
    let (0, root) = git(path, &["rev-parse", "--show-toplevel"], cancelled)? else {
        return None;
    };
    let root = root.trim_end();
    local(Path::new(root))?;
    let (0, rows) = git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "--branch",
            "-z",
            "--no-renames",
            "--ignore-submodules=all",
        ],
        cancelled,
    )?
    else {
        return None;
    };
    let mut rows = rows.split_terminator('\0');
    let branch = rows.next()?.strip_prefix("## ")?;
    let mut changes = Vec::new();
    for row in rows.by_ref().take(MAX_ROWS) {
        changes.push(json!({"status":row.get(..2)?,"path":row.get(3..)?}));
    }
    Some(json!({"root":root,"branch":branch,"changes":changes,"truncated":rows.next().is_some()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_probe_rejects_traversal_and_cancels() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("sub")).unwrap();
        assert!(files(&root.join("sub/.."), root, &|| false).is_none());
        assert!(files(root, root, &|| true).is_none());
        assert_eq!(
            files(root, root, &|| false).unwrap()["entries"][0]["name"],
            "sub"
        );
        assert_eq!(
            repository(root, "host", &|| false),
            Some(RepositoryProbe::Unassociated)
        );
    }

    #[test]
    fn local_worktree_is_read_only_and_remote_identity_is_sanitized() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        assert_eq!(git(root, &["init", "-q"], &|| false).unwrap().0, 0);
        assert_eq!(
            git(
                root,
                &[
                    "config",
                    "remote.origin.url",
                    "https://user@example.org/team/example.git"
                ],
                &|| false
            )
            .unwrap()
            .0,
            0
        );
        fs::write(root.join("item"), b"item").unwrap();
        let id = repository(root, "host", &|| false).unwrap();
        assert_eq!(
            id,
            RepositoryProbe::Found(LogicalRepository::Remote {
                authority: "example.org".into(),
                path: "team/example".into()
            })
        );
        assert_eq!(
            status(root, &|| false).unwrap()["changes"][0]["path"],
            "item"
        );
        assert!(!root.join(".git/index").exists());
    }
}
