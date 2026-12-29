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
mod workspace;

pub use bridge::{Command, DesktopEnv, DesktopState, Dispatch, Frame, ShellOption};
pub use ely_gpui_component::{Assets, init as init_components};
pub use settings::Preferences;
pub use settings_window::SettingsWindow;
pub use terminal_canvas::{TerminalInput, register_fonts};
pub use theme::{AgentStatusStyle, Backdrop, ThemeTokens, resolve_window_background};
pub use view::UiTerminalView;
pub use workspace::WorkspaceView;
