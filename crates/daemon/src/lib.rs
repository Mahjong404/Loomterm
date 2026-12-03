mod client;
mod events;
#[cfg(windows)]
mod handoff;
pub mod layout;
mod platform;
pub mod protocol;
mod registry;
pub mod remote_surface;
mod server;
pub mod surface;
#[cfg(windows)]
pub mod windows_default_terminal;
#[cfg(windows)]
#[doc(hidden)]
pub mod windows_registry;
pub mod workspace;

pub use client::{Client, default_root};

use std::time::Duration;

const REQUEST_TIME: Duration = Duration::from_secs(2);
const STOP_TIME: Duration = Duration::from_secs(10);

#[doc(hidden)]
pub fn serve(root: &std::path::Path, idle: Duration) -> anyhow::Result<()> {
    let endpoint = platform::Endpoint::new(root)?;
    #[cfg(windows)]
    match windows_default_terminal::Application::for_daemon(root) {
        Ok(Some(application)) => {
            return server::run_with_handoff(&endpoint, root, idle, application, false);
        }
        Ok(None) => {}
        Err(error) => eprintln!("loomterm-daemon: find Terminal Handoff application: {error:#}"),
    }
    server::run(&endpoint, root, idle)
}

/// Runs the Windows SCM's console-free entry point on the normal Daemon endpoint.
#[cfg(windows)]
#[doc(hidden)]
pub fn serve_com() -> anyhow::Result<()> {
    use anyhow::Context as _;

    let root = windows_default_terminal::production_root()?;
    let application = windows_default_terminal::Application::for_daemon(&root)?
        .context("find installed Loomterm Handoff binaries")?;
    anyhow::ensure!(
        application.enabled()?,
        "Loomterm is not the user's default terminal"
    );
    let endpoint = platform::Endpoint::new(&root)?;
    server::run_with_handoff(&endpoint, &root, Duration::from_secs(60), application, true)
}
