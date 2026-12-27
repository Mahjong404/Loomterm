//! Default-terminal activation routing shared by Local and Service hosts.
//! The routing decision is pure so it can be exercised without touching the
//! real Windows registry or starting a process.

use loom_core::ProviderMode;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HandoffTarget {
    ActiveInstance,
    Service,
    DesktopLocal,
    RetainedInService,
}

/// The provider supplies the PID of its authenticated GUI lease. Restrict
/// activation to that process, even when several data roots are running.
#[cfg(windows)]
pub fn open_desktop(root: &std::path::Path, pid: Option<u32>) -> std::io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE,
            SetForegroundWindow, ShowWindowAsync,
        },
    };
    unsafe extern "system" fn activate(hwnd: HWND, pid: LPARAM) -> i32 {
        let mut owner = 0;
        // SAFETY: EnumWindows provides a borrowed HWND for this callback.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner != pid as u32 || IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
            0
        }
    }
    if let Some(pid) = pid {
        // SAFETY: callback only receives a numeric PID and never retains HWNDs.
        unsafe { EnumWindows(Some(activate), pid as LPARAM) };
        return Ok(());
    }
    let desktop = std::env::current_exe()?.with_file_name("loomterm-desktop.exe");
    std::process::Command::new(desktop)
        .arg("--handoff-launch")
        .env("LOOMTERM_ROOT", root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
}

/// Route a default-terminal activation while preserving the online instance
/// as the sole authority. Local mode never starts Service as a side effect.
pub fn route_handoff(
    active_instance: bool,
    mode: ProviderMode,
    desktop_failed: bool,
) -> HandoffTarget {
    if active_instance {
        return HandoffTarget::ActiveInstance;
    }
    match (mode, desktop_failed) {
        (ProviderMode::Local, false) => HandoffTarget::DesktopLocal,
        (ProviderMode::Local, true) => HandoffTarget::DesktopLocal,
        (ProviderMode::Service, false) => HandoffTarget::Service,
        (ProviderMode::Service, true) => HandoffTarget::RetainedInService,
    }
}

/// Produce a private process-local COM class identifier for an isolated
/// validation root. It is deterministic for evidence collection and never
/// writes HKCU\Console\%%Startup or any machine-wide registry key.
pub fn private_class_id(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_instance_wins_every_mode() {
        assert_eq!(
            route_handoff(true, ProviderMode::Local, false),
            HandoffTarget::ActiveInstance
        );
        assert_eq!(
            route_handoff(true, ProviderMode::Service, false),
            HandoffTarget::ActiveInstance
        );
    }

    #[test]
    fn local_does_not_spawn_service() {
        assert_eq!(
            route_handoff(false, ProviderMode::Local, false),
            HandoffTarget::DesktopLocal
        );
        assert_eq!(
            route_handoff(false, ProviderMode::Local, true),
            HandoffTarget::DesktopLocal
        );
    }

    #[test]
    fn failed_service_desktop_retains_work() {
        assert_eq!(
            route_handoff(false, ProviderMode::Service, true),
            HandoffTarget::RetainedInService
        );
    }

    #[test]
    fn private_class_is_stable_and_uuid_shaped() {
        let first = private_class_id("target/runs/r4-validation");
        assert_eq!(first, private_class_id("target/runs/r4-validation"));
        assert_eq!(first.len(), 36);
        assert_eq!(&first[14..15], "5");
        assert!(matches!(&first[19..20], "8" | "9" | "a" | "b"));
    }
}
