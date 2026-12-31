pub mod backdrop;
pub mod handoff;
pub mod shells;
mod storage;
pub use handoff::{HandoffTarget, private_class_id, route_handoff};
pub use storage::{
    Probe, SafeStore, StartupGuard, endpoint, launcher, offline_policy, probe, resolve_root,
};
#[cfg(windows)]
pub mod install;
pub mod ipc;
#[cfg(windows)]
pub mod service_process;
pub mod shutdown;

/// Vertical lines and horizontal characters per system wheel notch.
pub fn wheel_settings() -> Option<(f32, f32)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES, SystemParametersInfoW,
        };
        let read = |action| {
            let mut value = 0u32;
            // Both GET actions synchronously write one UINT into this live buffer.
            let ok = unsafe { SystemParametersInfoW(action, 0, (&raw mut value).cast(), 0) };
            (ok != 0).then_some(value as f32)
        };
        Some((
            read(SPI_GETWHEELSCROLLLINES)?,
            read(SPI_GETWHEELSCROLLCHARS)?,
        ))
    }
    #[cfg(not(windows))]
    Some((1., 1.))
}
