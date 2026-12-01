use std::time::Instant;

#[cfg(test)]
mod tests;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::{Connection, Endpoint, Server, WakeHandle, lifecycle, spawn_detached};
#[cfg(windows)]
pub(crate) use windows::{Connection, Endpoint, Server, WakeHandle, lifecycle, spawn_detached};

pub(crate) enum Accept {
    Connection(Connection),
    Woken,
    TimedOut,
}

#[derive(Default)]
pub(crate) struct GuiOwner {
    #[cfg(windows)]
    process: Option<std::os::windows::io::OwnedHandle>,
}

impl GuiOwner {
    pub(crate) fn from_connection(connection: &Connection) -> Self {
        #[cfg(windows)]
        return Self {
            process: connection.peer_process(),
        };
        #[cfg(unix)]
        {
            let _ = connection;
            Self::default()
        }
    }

    pub(crate) fn exited(&self) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::{
                Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject,
            };

            self.process.as_ref().is_some_and(|process| {
                (unsafe { WaitForSingleObject(process.as_raw_handle(), 0) }) == WAIT_OBJECT_0
            })
        }
        #[cfg(unix)]
        false
    }
}

fn remaining_millis(deadline: Instant, max: u32) -> u32 {
    let remaining = deadline.saturating_duration_since(Instant::now());
    remaining.as_nanos().div_ceil(1_000_000).min(max.into()) as u32
}
