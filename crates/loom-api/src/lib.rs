//! Provider capabilities without transport framing or runtime handles.
#![forbid(unsafe_code)]

use loom_core::{
    AgentStateRecord, Axis, FocusReport, LoomError, PaneId, Policy, ReadKey, RepositoryGroup,
    TerminalId, Workspace,
};
use std::{collections::BTreeMap, path::PathBuf};

pub type Reply<T> = Result<T, LoomError>;

#[derive(serde::Deserialize)]
pub struct PolicySnapshot {
    pub policy: Policy,
    pub policy_rev: u64,
    pub policy_error: Option<LoomError>,
}

pub trait WorkspaceRead {
    /// Layout and its display metadata must come from one provider snapshot.
    type Metadata;
    fn layout(&mut self) -> Reply<(Workspace, Self::Metadata)>;
    fn policy(&mut self) -> Reply<PolicySnapshot>;
    fn agents(&mut self) -> Reply<(Vec<AgentStateRecord>, Option<u64>)>;
    fn repositories(&mut self, layout_rev: u64) -> Reply<BTreeMap<String, RepositoryGroup>>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewKey {
    pub instance_id: String,
    pub terminal_id: TerminalId,
    pub view_id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScrollAnchor {
    Tail,
    Relative(i32),
    Absolute(usize),
}

pub const STYLE_BOLD: u8 = 1 << 0;
pub const STYLE_ITALIC: u8 = 1 << 1;
pub const STYLE_UNDERLINE: u8 = 1 << 2;
pub const STYLE_DIM: u8 = 1 << 3;
pub const STYLE_STRIKEOUT: u8 = 1 << 4;

#[derive(Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct SearchSpan {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct SearchResult {
    pub total: usize,
    pub current: Option<usize>,
    pub match_offset: Option<usize>,
    pub highlights: Vec<SearchSpan>,
}

#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ViewportSnapshot {
    pub revision: u64,
    pub offset: usize,
    #[serde(default)]
    pub history_size: usize,
    /// True until the client explicitly navigates again. Rows follow the tail.
    pub anchor_lost: bool,
    pub rows: Vec<String>,
    /// UTF-8 row byte offsets. Only non-default styles occupy this bounded list.
    pub styles: Vec<Style>,
    pub styles_truncated: bool,
    pub columns: usize,
    pub lines: usize,
    pub images: Vec<ImageRef>,
    pub modes: ModeSnapshot,
    /// Column and row relative to the view, both zero-based.
    pub cursor: Option<(usize, usize)>,
    #[serde(default)]
    pub cursor_shape: u8,
    pub text_truncated: bool,
    pub images_truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Style {
    pub row: usize,
    pub start: usize,
    pub end: usize,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub inverse: bool,
    #[serde(default)]
    pub flags: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ModeSnapshot {
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    #[serde(default)]
    pub alt_screen: bool,
    #[serde(default)]
    pub alternate_scroll: bool,
    /// Off, X10, Normal, Button, Any.
    #[serde(default)]
    pub mouse_tracking: u8,
    /// X10, UTF-8, SGR.
    #[serde(default)]
    pub mouse_format: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum MouseGesture {
    Press(MouseButton),
    Release(MouseButton),
    Motion(Option<MouseButton>),
    Wheel { steps: i16, alternate: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MouseInput {
    pub revision: u64,
    pub column: u16,
    pub row: u16,
    pub modifiers: u8,
    pub gesture: MouseGesture,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ImageRef {
    pub version: u64,
    pub byte_len: usize,
    pub width: u32,
    pub height: u32,
    /// X, Y, width, height in cells.
    pub whole: [f32; 4],
    pub clip: [f32; 4],
    pub layer: u8,
}

/// A view key is fenced by the provider instance and live subscription.
/// Each input is reauthorized against ownership and the current control epoch.
pub trait TerminalViewSurface {
    fn snapshot(&mut self, view: &ViewKey) -> Reply<ViewportSnapshot>;
    fn image(&mut self, view: &ViewKey, revision: u64, version: u64) -> Reply<Vec<u8>>;
    fn scroll(&mut self, view: &ViewKey, anchor: ScrollAnchor) -> Reply<()>;
    fn search(
        &mut self,
        view: &ViewKey,
        query: String,
        case_sensitive: bool,
        index: Option<usize>,
    ) -> Reply<SearchResult>;
    fn focus(&mut self, view: &ViewKey, report: &FocusReport, presented: &ReadKey) -> Reply<()>;
}

pub trait TerminalControl {
    fn mouse(&mut self, view: &ViewKey, event: MouseInput) -> Reply<()>;
    fn key(&mut self, view: &ViewKey, key: String, modifiers: u8) -> Reply<()>;
    fn paste(&mut self, view: &ViewKey, revision: u64, text: String) -> Reply<()>;
    fn resize(&mut self, view: &ViewKey, columns: u16, rows: u16) -> Reply<()>;
}

/// A view only receives the two non-administrative slices.
///
/// ```
/// use loom_api::{TerminalView,ViewKey,ViewportSnapshot,Reply};
/// fn render(view:&mut dyn TerminalView,key:&ViewKey)->Reply<ViewportSnapshot>{
///     view.snapshot(key)
/// }
/// ```
/// ```compile_fail,E0599
/// use loom_api::{TerminalView, WorkspaceAdmin};
/// fn forbidden(view:&mut dyn TerminalView) { view.close("pane".into(), true, 1); }
/// ```
/// ```compile_fail,E0599
/// use loom_api::TerminalView;
/// fn forbidden(view:&mut dyn TerminalView) { view.kill("terminal"); }
/// ```
/// ```compile_fail,E0599
/// use loom_api::TerminalView;
/// fn forbidden(view:&mut dyn TerminalView) { view.stop(); }
/// ```
/// ```compile_fail,E0599
/// use loom_api::TerminalView;
/// fn forbidden(view:&mut dyn TerminalView) { view.terminate("terminal"); }
/// ```
pub trait TerminalView: TerminalViewSurface + TerminalControl {}
impl<T: TerminalViewSurface + TerminalControl + ?Sized> TerminalView for T {}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Placement {
    Tab { background: bool },
    Split { target: PaneId, axis: Axis },
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CreateTerminal {
    pub expected_layout_rev: u64,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub placement: Placement,
}

#[derive(Debug, Clone, Eq, PartialEq, serde::Deserialize)]
pub struct CreatedTerminal {
    pub terminal_id: TerminalId,
    pub layout_saved: bool,
    pub storage_err: Option<LoomError>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalDecision {
    Deny,
    Once,
    Session,
}

pub trait WorkspaceAdmin {
    fn create(&mut self, request: CreateTerminal) -> Reply<CreatedTerminal>;
    fn close(&mut self, pane: PaneId, terminate: bool, expected_layout_rev: u64) -> Reply<()>;
    fn decide(&mut self, approval_id: String, decision: ApprovalDecision) -> Reply<()>;
    fn change_policy(&mut self, expected_rev: u64, policy: Policy) -> Reply<u64>;
}
