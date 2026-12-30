//! Platform backdrop capabilities (Windows 11 Mica detection and Windows 10
//! Acrylic move smoothing) exposed without leaking unsafe or GUI types.

#[cfg(windows)]
mod windows {
    use std::sync::{
        OnceLock,
        atomic::{AtomicIsize, Ordering},
    };
    use windows_sys::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::{
                LibraryLoader::{GetModuleHandleW, GetProcAddress},
                SystemInformation::OSVERSIONINFOW,
            },
            UI::WindowsAndMessaging::{
                CallWindowProcW, GWLP_WNDPROC, GetPropW, RemovePropW, SWP_FRAMECHANGED,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetPropW, SetWindowLongPtrW,
                SetWindowPos, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NCDESTROY, WNDPROC,
            },
        },
        core::{BOOL, PCWSTR},
        s, w,
    };

    const ELEVEN: u32 = 22000;
    const MICA: u32 = 22621;
    const ACRYLIC: u32 = 4;
    const CLEAR: u32 = 2;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: u32 = 2;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    const BLURRED: PCWSTR = w!("LoomtermBlurred");
    const MOVING: PCWSTR = w!("LoomtermMoving");

    static GPUI: AtomicIsize = AtomicIsize::new(0);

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

    pub fn needs_win10_move_hook() -> bool {
        static NEEDED: OnceLock<bool> = OnceLock::new();
        *NEEDED.get_or_init(|| build().is_some_and(|b| b < ELEVEN))
    }

    pub fn install_move_hook(hwnd: isize) -> bool {
        if hwnd == 0 || !needs_win10_move_hook() {
            return false;
        }
        let window = hwnd as HWND;
        let prev = unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, moving as *const () as isize) };
        if prev == 0 {
            return false;
        }
        let kept = GPUI.swap(prev, Ordering::Relaxed);
        kept == 0 || kept == prev
    }

    pub fn set_blurred(hwnd: isize, on: bool) {
        if hwnd == 0 || !needs_win10_move_hook() {
            return;
        }
        let window = hwnd as HWND;
        if !on {
            unsafe { RemovePropW(window, BLURRED) };
            return;
        }
        unsafe {
            SetPropW(window, BLURRED, 1 as _);
            if !GetPropW(window, MOVING).is_null() {
                let _ = accent(window, CLEAR);
            }
        }
    }

    unsafe extern "system" fn moving(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let gpui: WNDPROC = unsafe { std::mem::transmute(GPUI.load(Ordering::Relaxed)) };
        let blurred = !unsafe { GetPropW(window, BLURRED) }.is_null();
        match message {
            WM_ENTERSIZEMOVE => {
                unsafe { SetPropW(window, MOVING, 1 as _) };
                if blurred {
                    let _ = accent(window, CLEAR);
                }
            }
            WM_EXITSIZEMOVE => {
                unsafe { RemovePropW(window, MOVING) };
                if blurred {
                    let _ = accent(window, ACRYLIC);
                    let flags =
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
                    unsafe { SetWindowPos(window, std::ptr::null_mut(), 0, 0, 0, 0, flags) };
                }
            }
            WM_NCDESTROY => {
                unsafe { RemovePropW(window, BLURRED) };
                unsafe { RemovePropW(window, MOVING) };
            }
            _ => {}
        }
        unsafe { CallWindowProcW(gpui, window, message, wparam, lparam) }
    }

    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        color: u32,
        animation: u32,
    }

    #[repr(C)]
    struct CompositionData {
        attribute: u32,
        data: *mut AccentPolicy,
        size: usize,
    }

    fn accent(window: HWND, state: u32) -> bool {
        type Set = unsafe extern "system" fn(HWND, *mut CompositionData) -> BOOL;
        let user32 = unsafe { GetModuleHandleW(w!("user32.dll")) };
        if user32.is_null() {
            return false;
        }
        let Some(found) = (unsafe { GetProcAddress(user32, s!("SetWindowCompositionAttribute")) })
        else {
            return false;
        };
        let set: Set = unsafe { std::mem::transmute(found) };
        let acrylic = state == ACRYLIC;
        let mut policy = AccentPolicy {
            state,
            flags: if acrylic { 0 } else { 2 },
            color: if acrylic { 1 << 24 } else { 0 },
            animation: 0,
        };
        let mut data = CompositionData {
            attribute: 0x13,
            data: &mut policy,
            size: size_of::<AccentPolicy>(),
        };
        unsafe { set(window, &mut data) != 0 }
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

/// Whether this OS build requires the Windows 10 Acrylic move-smoothing hook.
pub fn needs_win10_move_hook() -> bool {
    #[cfg(windows)]
    return windows::needs_win10_move_hook();
    #[cfg(not(windows))]
    false
}

/// Installs the Windows 10 Acrylic drag workaround on a Win32 HWND.
/// No-op on Windows 11+ and non-Windows platforms.
pub fn install_move_hook(hwnd: isize) -> bool {
    #[cfg(windows)]
    return windows::install_move_hook(hwnd);
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Marks a Win32 HWND as currently using Acrylic blur for the Windows 10 workaround.
pub fn set_blurred(hwnd: isize, on: bool) {
    #[cfg(windows)]
    windows::set_blurred(hwnd, on);
    #[cfg(not(windows))]
    {
        let _ = (hwnd, on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mica_is_windows_only() {
        assert!(cfg!(windows) || !supports_mica());
        assert!(cfg!(windows) || !needs_win10_move_hook());
    }
}
