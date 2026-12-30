#![forbid(unsafe_code)]
mod agent_status;
mod alerts;
mod approval;
mod bridge;
mod i18n;
mod layout;
mod readonly_panel;
mod settings;
mod settings_window;
mod shell;
mod shortcuts;
mod sidebar;
mod terminal_canvas;
mod theme;
mod ui_tokens;
mod view;
mod window_controls;
mod workspace;

use std::sync::OnceLock;

static WINDOW_CHROME_HOOK: OnceLock<fn(&mut gpui::Window)> = OnceLock::new();

/// Registers an optional platform hook invoked on newly created main and
/// auxiliary windows (used on Windows 11 to clear DWM's faint 1px outer border).
pub fn set_window_chrome_hook(hook: fn(&mut gpui::Window)) {
    let _ = WINDOW_CHROME_HOOK.set(hook);
}

pub(crate) fn apply_window_chrome(window: &mut gpui::Window) {
    if let Some(hook) = WINDOW_CHROME_HOOK.get() {
        hook(window);
    }
}

pub use bridge::{Command, DesktopEnv, DesktopState, Dispatch, Frame, ShellOption};
pub use ely_gpui_component::{Assets, init as init_components};
pub use settings::Preferences;
pub use settings_window::SettingsWindow;
pub use terminal_canvas::{TerminalInput, register_fonts};
pub use theme::{AgentStatusStyle, Backdrop, ThemeTokens, resolve_window_background};
pub use view::UiTerminalView;
pub use workspace::WorkspaceView;
