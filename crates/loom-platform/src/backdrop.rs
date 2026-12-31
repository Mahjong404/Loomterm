//! Windows 11 backdrop and frame capabilities behind a platform boundary.

#[cfg(windows)]
mod windows {
    use std::sync::{OnceLock, atomic::Ordering};
    use windows_sys::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::{
            Foundation::HWND,
            System::{
                LibraryLoader::{GetModuleHandleW, GetProcAddress},
                SystemInformation::OSVERSIONINFOW,
            },
        },
        s, w,
    };

    const ELEVEN: u32 = 22000;
    const MICA: u32 = 22621;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: u32 = 2;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    fn build() -> Option<u32> {
        let mut version: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
        version.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
        let status = unsafe { RtlGetVersion(&mut version) };
        (status == 0).then_some(version.dwBuildNumber)
    }

    pub fn supports_mica() -> bool {
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        *SUPPORTED.get_or_init(|| build().is_some_and(|b| b >= MICA))
    }

    pub fn apply_win11_frameless_chrome(hwnd: isize) -> bool {
        if hwnd == 0 || !build().is_some_and(|b| b >= ELEVEN) {
            return false;
        }
        // Signature matches `DwmSetWindowAttribute(HWND, DWORD, LPCVOID, DWORD) -> HRESULT`.
        // The stack-allocated `u32` arguments remain valid for the synchronous call duration.
        type DwmSet = unsafe extern "system" fn(HWND, u32, *const core::ffi::c_void, u32) -> i32;
        let dwmapi = unsafe { GetModuleHandleW(w!("dwmapi.dll")) };
        if dwmapi.is_null() {
            return false;
        }
        let Some(found) = (unsafe { GetProcAddress(dwmapi, s!("DwmSetWindowAttribute")) }) else {
            return false;
        };
        let set_attr: DwmSet = unsafe { std::mem::transmute(found) };
        let window = hwnd as HWND;
        let corner = DWMWCP_ROUND;
        let border = DWMWA_COLOR_NONE;
        let hr_corner = unsafe {
            set_attr(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const u32).cast(),
                size_of::<u32>() as u32,
            )
        };
        let hr_border = unsafe {
            set_attr(
                window,
                DWMWA_BORDER_COLOR,
                (&border as *const u32).cast(),
                size_of::<u32>() as u32,
            )
        };
        if hr_corner != 0 || hr_border != 0 {
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "DwmSetWindowAttribute failed (corner=0x{hr_corner:08x}, border=0x{hr_border:08x})"
                );
            }
        }
        hr_corner == 0 && hr_border == 0
    }
}

/// Suppresses Windows 11's default 1px DWM border ring and enforces rounded corners
/// on frameless client-decorated windows. No-op on Windows 10 and non-Windows.
pub fn apply_win11_frameless_chrome(hwnd: isize) -> bool {
    #[cfg(windows)]
    return windows::apply_win11_frameless_chrome(hwnd);
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Whether this OS build supports Windows 11 Mica / Mica Alt backdrops.
pub fn supports_mica() -> bool {
    #[cfg(windows)]
    return windows::supports_mica();
    #[cfg(not(windows))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mica_is_windows_only() {
        assert!(cfg!(windows) || !supports_mica());
    }
}
