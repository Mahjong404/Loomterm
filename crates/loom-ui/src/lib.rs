#![forbid(unsafe_code)]

mod agent_status;
mod approval;
mod layout;
mod readonly_panel;
mod repository;
mod settings;
mod terminal_canvas;
mod theme;
mod view;
mod workspace;

pub use agent_status::{
    AgentFilter, AgentSession, AgentState, FocusConsumer, FocusReport, matches_filter,
};
pub use approval::{
    ApprovalDecision, ApprovalModal, ApprovalRequest, ApprovalState, ControlLock, SecurityEntry,
    TakeoverState, TrustedSession,
};
pub use layout::{Breakpoints, ColumnMetrics, Side, clamp_sidebar_width};
pub use loom_api::{TerminalControl, TerminalViewSurface};
pub use readonly_panel::{FileEntry, GitChange, PanelError, ReadOnlyPanel};
pub use repository::{ProbeCache, RepositoryGroup, RepositoryKind, RepositoryProbe, group_panes};
pub use settings::{AboutCard, PolicyDocument, SettingsCopy, TrayPolicy, UiLanguage, UpdateStatus};
pub use terminal_canvas::{GridExtent, TerminalGrid, TerminalInput, grid_extent};
pub use theme::{MotionTokens, ThemeTokens};
pub use view::UiTerminalView;
pub use workspace::WorkspaceView;
