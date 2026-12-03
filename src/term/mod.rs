mod boxes;
mod busy;
mod clear;
mod click;
pub(crate) mod clipboard;
mod control;
mod drop;
mod find;
mod fonts;
pub mod frame;
pub(crate) mod graphics;
mod herdr;
pub mod ink;
pub mod input;
pub mod keys;
mod links;
#[cfg(target_os = "macos")]
pub mod mac;
mod paint;
pub(crate) use paint::drop_pictures;
mod pointer;
mod prompts;
pub(crate) mod reports;
pub(crate) mod scrollbar;
pub mod ssh;
mod view;
mod wheel;
#[cfg(windows)]
pub(crate) mod win32;
pub mod zoom;

pub use fonts::{ICONS, MONO, load_font};
#[cfg(unix)]
pub(crate) use loomterm_runtime::term::unix;
pub use loomterm_runtime::term::{
    ConfigUpdate, Events, Kind, Launch, Listener, Metadata, MetadataChange, Pty, PtyEvent, Quote,
    Record, Records, RuntimeConfig, Shell, ShutdownOutcome, State, TerminalPalette, fit, mouse,
    shell, spawn,
};
#[cfg(windows)]
pub use loomterm_runtime::term::{Raw, adopt};
#[cfg(windows)]
pub(crate) use loomterm_runtime::term::{env, procs};
pub(crate) use loomterm_runtime::term::{file_uri, pty::stop_all};
pub(crate) use loomterm_runtime::term::{marks, notify, palette, pty, status};
pub use view::{BLINK, TerminalEvent, TerminalView};
#[cfg(windows)]
pub use wheel::keep as keep_wheel;
