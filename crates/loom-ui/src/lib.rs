#![forbid(unsafe_code)]
mod alerts;
mod approval;
mod bridge;
mod i18n;
mod layout;
mod readonly_panel;
mod settings;
mod shell;
mod sidebar;
mod terminal_canvas;
mod theme;
mod view;
mod workspace;

pub use bridge::{Command, DesktopState, Dispatch, Frame};
pub use ely_gpui_component::{Assets, init as init_components};
pub use settings::Preferences;
pub use terminal_canvas::{TerminalInput, register_fonts};
pub use theme::ThemeTokens;
pub use view::UiTerminalView;
pub use workspace::WorkspaceView;
