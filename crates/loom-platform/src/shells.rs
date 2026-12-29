//! Cross-platform detection of available user shells and home directory.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedShell {
    pub id: String,
    pub name: String,
    pub argv: Vec<String>,
}

/// Returns the user's home directory, falling back to `C:\` / `/` if unavailable.
pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| {
        if cfg!(windows) {
            PathBuf::from(r"C:\")
        } else {
            PathBuf::from("/")
        }
    })
}

/// Detects installed interactive shells in user-friendly display order.
pub fn detect_shells() -> Vec<DetectedShell> {
    #[cfg(windows)]
    return windows::detect();
    #[cfg(not(windows))]
    return unix::detect();
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };

    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn read_reg_sz(root: HKEY, subkey: &str, value: &str) -> Option<String> {
        let sub = wide(subkey);
        let val = wide(value);
        let mut size: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                root,
                sub.as_ptr(),
                val.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != 0 || size < 2 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let status = unsafe {
            RegGetValueW(
                root,
                sub.as_ptr(),
                val.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]);
        (!text.is_empty()).then_some(text)
    }

    fn enum_subkeys(root: HKEY, subkey: &str) -> Vec<String> {
        let sub = wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(root, sub.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
            return Vec::new();
        }
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    hkey,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != 0 {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
            index += 1;
        }
        unsafe { RegCloseKey(hkey) };
        names
    }

    fn find_in_path(name: &str) -> Option<String> {
        let path_var = std::env::var_os("PATH")?;
        let candidate_name = if name.ends_with(".exe") {
            name.to_owned()
        } else {
            format!("{name}.exe")
        };
        for dir in std::env::split_paths(&path_var) {
            let full = dir.join(&candidate_name);
            if full.is_file() {
                return Some(full.display().to_string());
            }
        }
        None
    }

    fn git_bash() -> Option<String> {
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            if let Some(install) = read_reg_sz(root, r"SOFTWARE\GitForWindows", "InstallPath") {
                let bash = Path::new(&install).join(r"bin\bash.exe");
                if bash.is_file() {
                    return Some(bash.display().to_string());
                }
            }
        }
        let fallback = Path::new(r"C:\Program Files\Git\bin\bash.exe");
        fallback.is_file().then(|| fallback.display().to_string())
    }

    fn wsl_distributions() -> Vec<String> {
        enum_subkeys(HKEY_CURRENT_USER, LXSS)
            .into_iter()
            .filter_map(|key| {
                read_reg_sz(
                    HKEY_CURRENT_USER,
                    &format!(r"{LXSS}\{key}"),
                    "DistributionName",
                )
            })
            .filter(|name| !name.starts_with("docker-desktop"))
            .collect()
    }

    pub fn detect() -> Vec<DetectedShell> {
        let mut found = Vec::new();
        for (id, label, exe) in [
            ("pwsh", "PowerShell 7", "pwsh"),
            ("powershell", "Windows PowerShell", "powershell"),
            ("cmd", "Command Prompt", "cmd"),
        ] {
            if let Some(program) = find_in_path(exe) {
                found.push(DetectedShell {
                    id: id.into(),
                    name: label.into(),
                    argv: vec![program],
                });
            }
        }
        if let Some(bash) = git_bash() {
            found.push(DetectedShell {
                id: "git-bash".into(),
                name: "Git Bash".into(),
                argv: vec![bash],
            });
        }
        if let Some(wsl) = find_in_path("wsl") {
            for distro in wsl_distributions() {
                found.push(DetectedShell {
                    id: format!("wsl:{distro}"),
                    name: format!("{distro} (WSL)"),
                    argv: vec![wsl.clone(), "-d".into(), distro],
                });
            }
        }
        found
    }
}

#[cfg(not(windows))]
mod unix {
    use super::*;

    pub fn detect() -> Vec<DetectedShell> {
        let mut found = Vec::new();
        let mut seen = Vec::new();
        if let Ok(shell) = std::env::var("SHELL")
            && Path::new(&shell).is_file()
        {
            let name = Path::new(&shell)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| shell.clone());
            seen.push(shell.clone());
            found.push(DetectedShell {
                id: format!("default:{name}"),
                name,
                argv: vec![shell],
            });
        }
        for (id, name, path) in [
            ("zsh", "zsh", "/bin/zsh"),
            ("bash", "bash", "/bin/bash"),
            ("fish", "fish", "/opt/homebrew/bin/fish"),
            ("fish-usr", "fish", "/usr/bin/fish"),
        ] {
            if !seen.iter().any(|s| s == path) && Path::new(path).is_file() {
                seen.push(path.into());
                found.push(DetectedShell {
                    id: id.into(),
                    name: name.into(),
                    argv: vec![path.into()],
                });
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_dir_is_absolute() {
        assert!(home_dir().is_absolute());
    }

    #[test]
    fn detected_shells_have_non_empty_argv() {
        for shell in detect_shells() {
            assert!(!shell.id.is_empty());
            assert!(!shell.name.is_empty());
            assert!(!shell.argv.is_empty());
        }
    }
}
