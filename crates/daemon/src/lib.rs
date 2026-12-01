mod client;
mod events;
mod platform;
pub mod protocol;
mod registry;
pub mod remote_surface;
mod server;
pub mod surface;

pub use client::{Client, default_root};

use std::time::Duration;

use anyhow::Context;

const REQUEST_TIME: Duration = Duration::from_secs(2);
const STOP_TIME: Duration = Duration::from_secs(10);

#[doc(hidden)]
pub fn serve(
    root: &std::path::Path,
    idle: Duration,
    require_independent: bool,
) -> anyhow::Result<()> {
    if require_independent {
        platform::lifecycle(true).context("verify Daemon lifecycle")?;
    }
    let endpoint = platform::Endpoint::new(root)?;
    server::run(&endpoint, root.join("shell-integration"), idle)
}
