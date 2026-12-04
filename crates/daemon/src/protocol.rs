use std::{
    io::{self, Read, Write},
    path::PathBuf,
};

use crate::surface::{ImagePage, SurfaceChunk, SurfacePoint, SurfaceUpdate};
use loomterm_runtime::term::{clipboard, pty::DesktopEvent};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub const MAX_FRAME: usize = 64 * 1024;
pub const WORKSPACE_CHANGED: i32 = -32013;
pub const VERSION: u32 = 4;
pub const SURFACE_EXPIRED: i32 = -32010;
pub const DESKTOP_BUSY: i32 = -32011;
pub const NOTIFICATION_LIMIT: usize = 32;
// An OSC 5522 refusal can echo the request ID and add framing and a status.
pub const DESKTOP_REPLY_PART: usize = clipboard::BODY + 64;
pub const DESKTOP_REPLY_MAX: usize = 64 * 1024 * 1024;
pub const CAPABILITIES: &[&str] = &[
    "terminal.v1",
    "events.v1",
    "surface.v1",
    "gui.v1",
    "graphics.v1",
    "desktop.v1",
    "workspace.v1",
];
const METHODS: &[&str] = &[
    "hello",
    "status",
    "stop",
    "create",
    "list",
    "inspect",
    "terminal_metadata",
    "close",
    "input",
    "paste",
    "resize",
    "read",
    "read_selection",
    "tail",
    "input_modes",
    "configure",
    "events",
    "surface",
    "surface_page",
    "image_page",
    "graphics_focus",
    "desktop_event",
    "desktop_commit",
    "desktop_reply",
    "notification_reply",
    "scroll",
    "scroll_to",
    "reset_input_modes",
    "clear",
    "jump_prompt",
    "search",
    "gui_attach",
    "gui_detach",
    "workspace",
    "workspace_edit",
    "visible_surfaces",
];

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Hello,
    Status,
    Stop,
    Create(LaunchSpec),
    List {
        #[serde(default)]
        after: u64,
        #[serde(default = "page_size")]
        limit: usize,
    },
    Inspect {
        terminal: String,
    },
    TerminalMetadata {
        terminal: String,
    },
    SshFilesRoute {
        terminal: String,
        lease: String,
        host: String,
        cwd: String,
    },
    Close {
        terminal: String,
    },
    Input {
        terminal: String,
        bytes: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gui: Option<String>,
    },
    Paste {
        terminal: String,
        lease: String,
        text: String,
        bracketed: bool,
    },
    Resize {
        terminal: String,
        size: GridSize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gui: Option<String>,
    },
    Read {
        terminal: String,
        #[serde(default)]
        offset: usize,
        lines: usize,
    },
    ReadSelection {
        terminal: String,
        grid_epoch: u64,
        start: SurfacePoint,
        end: SurfacePoint,
    },
    Tail {
        terminal: String,
        lines: Option<usize>,
    },
    InputModes {
        terminal: String,
    },
    Configure {
        terminal: String,
        config: Option<Config>,
        palette: Option<Palette>,
    },
    Events {
        #[serde(default)]
        after: u64,
        #[serde(default)]
        wait_ms: u32,
    },
    Surface {
        terminal: String,
        since: Option<u64>,
    },
    SurfacePage {
        terminal: String,
        revision: u64,
        start: usize,
        row: Option<usize>,
    },
    ImagePage {
        terminal: String,
        revision: u64,
        version: u64,
        offset: usize,
    },
    GraphicsFocus {
        lease: String,
        terminal: Option<String>,
    },
    DesktopEvent {
        lease: String,
        terminal: String,
    },
    DesktopCommit {
        lease: String,
        terminal: String,
        ticket: u64,
    },
    DesktopReply {
        lease: String,
        terminal: String,
        ticket: u64,
        bytes: String,
        finished: bool,
    },
    NotificationReply {
        lease: String,
        terminal: String,
        response: NotificationReply,
    },
    Scroll {
        terminal: String,
        lines: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gui: Option<String>,
    },
    ScrollTo {
        terminal: String,
        offset: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gui: Option<String>,
    },
    ResetInputModes {
        terminal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gui: Option<String>,
    },
    Clear {
        terminal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gui: Option<String>,
    },
    JumpPrompt {
        terminal: String,
        up: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gui: Option<String>,
    },
    GuiAttach {
        token: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
    },
    Search {
        lease: String,
        terminal: String,
        query: String,
        backwards: bool,
    },
    GuiDetach {
        token: String,
    },
    Workspace {
        offset: usize,
        revision: Option<u64>,
        instance: Option<String>,
    },
    WorkspaceEdit {
        revision: u64,
        instance: String,
        edit: Box<crate::workspace::Edit>,
        config: Option<Config>,
        palette: Option<Palette>,
    },
    VisibleSurfaces {
        lease: String,
        terminals: Vec<String>,
    },
}

impl Request {
    pub fn gui_attach(token: Option<String>) -> Self {
        Self::GuiAttach {
            token,
            version: Some(VERSION),
        }
    }
}

fn page_size() -> usize {
    4
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchSpec {
    pub cwd: PathBuf,
    #[serde(default)]
    pub program: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    pub shell_integration: Option<bool>,
    #[serde(default)]
    pub size: GridSize,
    pub config: Option<Config>,
    pub palette: Option<Palette>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GridSize {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Default for GridSize {
    fn default() -> Self {
        Self {
            columns: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub scrollback: usize,
    pub cursor: Cursor,
    pub blink: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cursor {
    Block,
    Hollow,
    Underline,
    Beam,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    pub ansi: [[u8; 3]; 16],
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Workspace,
    Handoff,
    Desktop,
    Created,
    Exited,
    Metadata,
    Surface,
    Stopping,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Event {
    pub sequence: u64,
    pub terminal: Option<String>,
    pub kind: EventKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<TerminalState>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Instance {
    pub id: String,
    pub pid: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Ready,
    Stopping,
    Stopped,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TerminalState {
    Running,
    Stopping,
    Exited { code: Option<i32> },
    Stopped,
    Failed { message: String },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TerminalStatus {
    pub terminal: String,
    pub pid: u32,
    pub state: TerminalState,
    pub title: String,
    /// Reported directory for display. When remote is present, this path is on that host.
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteFolder>,
    pub shell: ShellPhase,
    pub command_status: Option<i32>,
    pub agent: Option<AgentPhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
}

impl TerminalStatus {
    pub fn local_cwd(&self) -> &str {
        self.remote
            .as_ref()
            .map_or(self.cwd.as_str(), |remote| remote.local_cwd.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFolder {
    pub host: String,
    pub local_cwd: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellPhase {
    Busy,
    Prompting,
    Reading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPhase {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply {
    Hello {
        version: u32,
        capabilities: Vec<String>,
    },
    Status {
        phase: Phase,
        terminals: usize,
    },
    Terminal {
        status: TerminalStatus,
    },
    SshFilesRoute {
        route: Option<Vec<String>>,
    },
    Terminals {
        terminals: Vec<TerminalStatus>,
        next: Option<u64>,
    },
    Text {
        text: String,
    },
    InputModes {
        modes: u32,
        win32: bool,
    },
    Search {
        matched: bool,
    },
    Events {
        events: Vec<Event>,
        next: u64,
        resync: bool,
    },
    Surface {
        update: SurfaceUpdate,
    },
    SurfacePage {
        page: SurfaceChunk,
    },
    ImagePage {
        page: ImagePage,
    },
    Desktop {
        event: Option<DesktopRequest>,
    },
    DesktopCommit {
        millis: u32,
    },
    GuiAttached {
        token: String,
        lease_ms: u32,
    },
    GuiBusy {
        retry_ms: u32,
    },
    Workspace {
        page: Box<crate::workspace::WorkspacePage>,
    },
    WorkspaceEdited {
        revision: u64,
        pane: Option<crate::workspace::PaneId>,
    },
    Ok,
    Error {
        code: i32,
        message: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DesktopRequest {
    pub terminal: String,
    pub ticket: u64,
    pub event: DesktopEvent,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotificationReply {
    Activated { id: String },
    Alive { id: String, active: Vec<String> },
    Untracked { id: String },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Response {
    pub instance: Instance,
    #[serde(flatten)]
    pub reply: Reply,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Call {
    pub jsonrpc: String,
    pub id: u64,
    #[serde(flatten)]
    pub request: Request,
}

#[derive(Deserialize)]
pub(crate) struct IncomingCall {
    pub jsonrpc: String,
    pub id: u64,
    pub method: String,
    pub params: Option<Value>,
}

impl IncomingCall {
    pub(crate) fn request(self) -> Result<Request, (i32, &'static str)> {
        if self.jsonrpc != "2.0" {
            return Err((-32600, "unsupported JSON RPC version"));
        }
        if !METHODS.contains(&self.method.as_str()) {
            return Err((-32601, "unknown method"));
        }
        let mut value = serde_json::json!({ "method": self.method });
        if let Some(params) = self.params {
            value["params"] = params;
        }
        serde_json::from_value(value).map_err(|_| (-32602, "invalid method parameters"))
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Answer {
    pub jsonrpc: String,
    pub id: u64,
    pub instance: Instance,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Result(Reply),
    Error { code: i32, message: String },
}

pub(crate) fn read<T: DeserializeOwned>(stream: &mut impl Read) -> io::Result<T> {
    let mut header = [0; 4];
    stream.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid frame length",
        ));
    }
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload)?;
    Ok(serde_json::from_slice(&payload)?)
}

pub(crate) fn write<T: Serialize>(stream: &mut impl Write, value: &T) -> io::Result<()> {
    let mut frame = BoundedFrame(Vec::new());
    serde_json::to_writer(&mut frame, value)?;
    stream.write_all(&(frame.0.len() as u32).to_be_bytes())?;
    stream.write_all(&frame.0)
}

struct BoundedFrame(Vec<u8>);

impl Write for BoundedFrame {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_FRAME - self.0.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "message exceeds 64 KiB",
            ));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_actions_round_trip_through_rpc_dispatch() {
        for (method, params) in [
            (
                "reset_input_modes",
                serde_json::json!({"terminal": "sample"}),
            ),
            ("clear", serde_json::json!({"terminal": "sample"})),
            (
                "jump_prompt",
                serde_json::json!({"terminal": "sample", "up": true}),
            ),
            (
                "scroll_to",
                serde_json::json!({"terminal": "sample", "offset": 12}),
            ),
        ] {
            let incoming = IncomingCall {
                jsonrpc: "2.0".into(),
                id: 1,
                method: method.into(),
                params: Some(params),
            };
            let request = incoming.request().expect(method);
            assert_eq!(serde_json::to_value(request).unwrap()["method"], method);
        }
    }

    #[test]
    fn frame_stops_at_the_payload_boundary() {
        let mut bytes = Vec::new();
        write(&mut bytes, &Request::Status).unwrap();
        write(&mut bytes, &Request::Stop).unwrap();
        let mut stream = bytes.as_slice();
        assert!(matches!(
            read::<Request>(&mut stream).unwrap(),
            Request::Status
        ));
        assert!(matches!(
            read::<Request>(&mut stream).unwrap(),
            Request::Stop
        ));
        assert!(stream.is_empty());
    }

    #[test]
    fn frames_reject_oversized_and_truncated_input() {
        for length in [0, MAX_FRAME as u32 + 1, u32::MAX] {
            assert_eq!(
                read::<Request>(&mut length.to_be_bytes().as_slice())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData,
            );
        }
        assert_eq!(
            read::<Request>(&mut 4_u32.to_be_bytes().as_slice())
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof,
        );
    }
}
