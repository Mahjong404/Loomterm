use std::time::Instant;

#[cfg(test)]
mod tests;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::{Connection, Endpoint, Server, WakeHandle, spawn_detached, verify_detached};
#[cfg(windows)]
pub(crate) use windows::{
    Connection, Endpoint, Server, WakeHandle, spawn_detached, verify_detached,
};

pub(crate) enum Accept {
    Connection(Connection),
    Woken,
    TimedOut,
}

fn remaining_millis(deadline: Instant, max: u32) -> u32 {
    let remaining = deadline.saturating_duration_since(Instant::now());
    remaining.as_nanos().div_ceil(1_000_000).min(max.into()) as u32
}
