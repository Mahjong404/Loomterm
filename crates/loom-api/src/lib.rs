//! Provider capabilities without transport framing or runtime handles.
#![forbid(unsafe_code)]

use loom_core::{AgentStateRecord, FocusReport, LoomError, Policy, ReadKey, TerminalId, Workspace};

pub type Reply<T> = Result<T, LoomError>;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TerminalSummary {
    pub terminal_id: TerminalId,
    pub title: String,
    pub running: bool,
}

pub trait WorkspaceRead {
    fn list(&self) -> Reply<Vec<TerminalSummary>>;
    fn layout(&self) -> Reply<Workspace>;
    fn inspect(&self, terminal_id: &str) -> Reply<TerminalSummary>;
    fn agents(&self, terminal_id: &str) -> Reply<Vec<AgentStateRecord>>;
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
}

#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ViewportSnapshot {
    pub revision: u64,
    pub offset: usize,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ModeSnapshot {
    pub application_cursor: bool,
    pub bracketed_paste: bool,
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
    fn focus(&mut self, view: &ViewKey, report: &FocusReport, presented: &ReadKey) -> Reply<()>;
}

pub trait TerminalControl {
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
pub struct CreateTerminal {
    pub request_id: String,
    pub argv: Vec<String>,
    pub background: bool,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CreatedTerminal {
    pub terminal_id: TerminalId,
    pub layout_saved: bool,
    pub storage_err: Option<LoomError>,
}

pub trait WorkspaceAdmin {
    fn create(&self, request: CreateTerminal) -> Reply<CreatedTerminal>;
    fn close(&self, terminal_id: &str) -> Reply<()>;
    fn kill(&self, terminal_id: &str) -> Reply<()>;
    fn decide(&self, approval_id: &str, approved: bool) -> Reply<()>;
    fn policy(&self) -> Reply<(u64, Policy)>;
    fn change_policy(&self, expected_rev: u64, policy: Policy) -> Reply<u64>;
}
