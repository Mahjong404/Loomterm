pub mod app;
pub mod blur;
pub mod control;
#[cfg(windows)]
pub mod defterm;
#[cfg(windows)]
pub mod explorer;
pub mod files;
pub mod git;
pub mod i18n;
pub mod interface;
pub mod keymap;
pub mod menus;
pub mod pet;
pub mod product;
pub mod profiles;
#[cfg(windows)]
pub use loomterm_daemon::windows_registry as registry;
pub mod remote_gui;
pub mod sessions;
pub mod settings;
pub mod term;
#[cfg(all(test, target_os = "linux"))]
mod testlog;
#[cfg(all(test, target_os = "linux"))]
mod testx11;
pub mod themes;
pub mod updates;
pub mod workspace;
