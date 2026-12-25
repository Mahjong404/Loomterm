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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScrollAnchor {
    Tail,
    Logical { line: u64, column: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModeSnapshot {
    pub revision: u64,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImageRef {
    pub image_id: u32,
    pub generation: u64,
    pub byte_len: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewportSnapshot {
    pub revision: u64,
    pub anchor: ScrollAnchor,
    pub rows: Vec<String>,
    pub images: Vec<ImageRef>,
    pub modes: ModeSnapshot,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RowDelta {
    pub base_revision: u64,
    pub revision: u64,
    pub rows: Vec<(u32, String)>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ImageChunk {
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// Reading and scrolling never acknowledge Agent results.
pub trait TerminalViewSurface {
    fn snapshot(&self, view: &ViewKey) -> Reply<ViewportSnapshot>;
    fn delta(&self, view: &ViewKey, base_revision: u64) -> Reply<RowDelta>;
    fn image(&self, view: &ViewKey, image: &ImageRef, offset: u64, limit: u32)
    -> Reply<ImageChunk>;
    fn scroll(&self, view: &ViewKey, anchor: ScrollAnchor) -> Reply<()>;
    fn focus(&self, view: &ViewKey, report: &FocusReport, presented: &ReadKey) -> Reply<()>;
}

/// Display settings and unrelated layout changes have no bearing on a bound
/// control operation.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ControlTarget {
    pub instance_id: String,
    pub terminal_id: TerminalId,
    pub auth_epoch: u64,
    pub control_epoch: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlIntent {
    Acquire,
    Release,
    HandBack,
}

pub trait TerminalControl {
    fn input(&self, target: &ControlTarget, bytes: &[u8]) -> Reply<()>;
    fn resize(&self, target: &ControlTarget, columns: u16, rows: u16) -> Reply<()>;
    fn transfer(&self, target: &ControlTarget, intent: ControlIntent) -> Reply<ControlTarget>;
}

/// A view only receives the two non-administrative slices.
///
/// ```
/// use loom_api::{TerminalView,ViewKey,ViewportSnapshot,Reply};
/// fn render(view:&dyn TerminalView,key:&ViewKey)->Reply<ViewportSnapshot>{
///     view.snapshot(key)
/// }
/// ```
/// ```compile_fail,E0599
/// use loom_api::{TerminalView, WorkspaceAdmin};
/// fn forbidden(view:&dyn TerminalView) { view.kill("terminal"); }
/// ```
/// ```compile_fail,E0599
/// use loom_api::TerminalView;
/// fn forbidden(view:&dyn TerminalView) { view.stop(); }
/// ```
/// ```compile_fail,E0599
/// use loom_api::TerminalView;
/// fn forbidden(view:&dyn TerminalView) { view.terminate("terminal"); }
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
