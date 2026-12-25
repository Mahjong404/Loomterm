pub mod clear;
pub mod clipboard;
#[cfg(windows)]
pub mod env;
pub mod graphics;
pub mod herdr;
pub mod keys;
pub mod marks;
pub mod mouse;
pub mod notify;
pub mod palette;
#[cfg(windows)]
pub mod procs;
pub mod program;
pub mod prompts;
pub mod pty;
mod quote;
pub mod shell;
pub mod ssh;
pub mod status;
mod tail;
mod tap;
mod titles;
#[cfg(unix)]
pub mod unix;
pub mod views;
#[cfg(windows)]
pub mod wsl;

pub use palette::TerminalPalette;
pub use pty::{
    ConfigUpdate, Events, Launch, Listener, Metadata, MetadataChange, Pty, PtyEvent, RuntimeConfig,
    Shell, ShutdownOutcome, fit, spawn,
};
#[cfg(windows)]
pub use pty::{Raw, adopt};
pub use quote::{Quote, typed};
pub use status::{Kind, Record, Records, State};
pub use tail::tail;
pub use tap::folder::file_uri;
