//! R2 control RPC and independently budgeted, one-object media connections.
#![forbid(unsafe_code)]

use loom_core::{ErrorCode, LoomError};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

mod media;
mod wire;
pub use media::*;
pub use wire::*;

pub type Result<T> = std::result::Result<T, LoomError>;
pub type Response = Result<serde_json::Value>;
// v3 adds mouse input, search, absolute scroll and scrollback configuration.
// A v2 peer must fail the handshake before receiving an unknown action.
pub const VERSION: u32 = 3;
pub const RESULT_LIMIT: usize = 32;
pub const RESULT_SECS: u64 = 30;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub version: u32,
    pub env_id: String,
    pub instance_id: String,
}

impl Hello {
    pub fn verify(&self, actual: &Self) -> Result<()> {
        if self.version != VERSION || actual.version != VERSION {
            Err(LoomError::new(
                ErrorCode::ProtocolMismatch,
                "control_version",
            ))
        } else if self.env_id != actual.env_id || self.instance_id != actual.instance_id {
            Err(LoomError::new(
                ErrorCode::InstanceChanged,
                "provider_identity",
            ))
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub request_id: String,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    OutputSnapshot,
    CommandStream,
    Send,
    Run,
    Kill,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Status,
    Policy,
    PolicyUpdate {
        expected_rev: u64,
        policy: loom_core::Policy,
    },
    SetScrollback {
        lines: u32,
    },
    DesktopLease,
    List,
    ListPage {
        state: Option<String>,
        limit: u32,
        cursor: Option<String>,
    },
    Groups,
    GroupCreate {
        expected_layout_rev: u64,
        name: String,
    },
    GroupAssign {
        expected_layout_rev: u64,
        target: String,
        group: Option<String>,
    },
    GroupDelete {
        expected_layout_rev: u64,
        target: String,
    },
    Receipt {
        id: String,
    },
    Inspect {
        target: String,
    },
    New {
        expected_layout_rev: u64,
        argv: Vec<String>,
        cwd: PathBuf,
        background: bool,
    },
    Read {
        target: String,
    },
    Send {
        target: String,
        text: String,
        enter: bool,
    },
    Wait {
        target: String,
    },
    Run {
        target: String,
        command: String,
    },
    ResultWait {
        target: String,
        command_id: String,
    },
    ReadResult {
        target: String,
        command_id: String,
    },
    Watch {
        target: Option<String>,
        cursor: Option<String>,
        timeout_ms: u64,
    },
    TerminalKey {
        target: String,
        key: String,
        modifiers: u8,
    },
    Kill {
        target: String,
    },
    AccessStatus,
    AccessRevoke {
        target: String,
    },
    AccessHandback {
        target: String,
    },
    AccessApprove {
        target: String,
        mode: String,
    },
    AccessDeny {
        target: String,
    },
    ApprovalRequest {
        target: String,
        scope: ApprovalScope,
    },
    ApprovalClaim {
        target: String,
    },
    ApprovalSimulator {
        enabled: bool,
    },
    AgentEmit {
        target: String,
        fact: loom_core::AgentFact,
        task_id: Option<String>,
        source_seq: Option<u64>,
        reason: String,
    },
    AgentList {
        target: Option<String>,
    },
    AgentMarkRead {
        target: String,
        session_id: String,
        published_epoch: u64,
    },
    FocusReport {
        view_id: String,
        report: loom_core::FocusReport,
        presented: loom_core::ReadKey,
    },
    Close {
        target: String,
        terminate: bool,
    },

    StopIfIdle,
    StopWait,
    StopTerminate,
    StopCancel,
    StopRetry,
    StopForce,
    PaneDetach {
        expected_layout_rev: u64,
        target: String,
    },
    TabDetach {
        expected_layout_rev: u64,
        target: String,
    },
    TabClose {
        expected_layout_rev: u64,
        target: String,
    },
    Interrupt {
        target: String,
    },
    Attach {
        target: String,
    },
    AttachView {
        target: String,
        view_id: String,
        mode: String,
    },
    AttachSnapshot {
        target: String,
        view_id: String,
    },
    Detach {
        target: String,
    },
    Split {
        expected_layout_rev: u64,
        target: String,
        other: String,
    },
    PaneSplit {
        target: String,
        axis: loom_core::Axis,
        argv: Vec<String>,
        cwd: PathBuf,
        expected_layout_rev: u64,
    },
    PaneAttach {
        target: String,
        terminal_id: String,
        axis: loom_core::Axis,
        expected_layout_rev: u64,
    },
    TabAttach {
        target: String,
        expected_layout_rev: u64,
    },
    PaneClose {
        target: String,
        terminate: bool,
        expected_layout_rev: u64,
    },
    RepoStatus,
    FilesList {
        path: PathBuf,
        root: PathBuf,
        generation: u64,
    },
    GitStatus {
        path: PathBuf,
        generation: u64,
    },
    PanelCancel {
        generation: u64,
    },
    Layout,
    Subscribe {
        target: String,
        view_id: String,
        control: bool,
    },
    Unsubscribe {
        view_id: String,
    },
    RenewMedia {
        view_id: String,
    },
    Key {
        target: String,
        view_id: String,
        key: String,
        modifiers: u8,
    },
    Resize {
        target: String,
        view_id: String,
        columns: u16,
        rows: u16,
    },
    Scroll {
        target: String,
        view_id: String,
        offset: i32,
    },
    ScrollAbsolute {
        target: String,
        view_id: String,
        offset: usize,
    },
    Search {
        target: String,
        view_id: String,
        query: String,
        case_sensitive: bool,
        index: Option<usize>,
    },
    Mouse {
        target: String,
        view_id: String,
        event: loom_api::MouseInput,
    },
    Paste {
        target: String,
        view_id: String,
        revision: u64,
        text: String,
    },
    Handoff {
        payload: Vec<u64>,
        title: String,
    },
}

impl Action {
    pub fn layout_revision(&mut self) -> Option<&mut u64> {
        match self {
            Self::New {
                background: true, ..
            } => None,
            Self::PaneDetach {
                expected_layout_rev,
                ..
            }
            | Self::TabDetach {
                expected_layout_rev,
                ..
            }
            | Self::TabClose {
                expected_layout_rev,
                ..
            }
            | Self::GroupCreate {
                expected_layout_rev,
                ..
            }
            | Self::GroupAssign {
                expected_layout_rev,
                ..
            }
            | Self::GroupDelete {
                expected_layout_rev,
                ..
            }
            | Self::Split {
                expected_layout_rev,
                ..
            }
            | Self::New {
                expected_layout_rev,
                ..
            }
            | Self::PaneSplit {
                expected_layout_rev,
                ..
            }
            | Self::PaneAttach {
                expected_layout_rev,
                ..
            }
            | Self::TabAttach {
                expected_layout_rev,
                ..
            }
            | Self::PaneClose {
                expected_layout_rev,
                ..
            } => Some(expected_layout_rev),
            _ => None,
        }
    }

    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Inspect { target }
            | Self::Read { target }
            | Self::Run { target, .. }
            | Self::ReadResult { target, .. }
            | Self::ResultWait { target, .. }
            | Self::TerminalKey { target, .. }
            | Self::Kill { target }
            | Self::AccessHandback { target }
            | Self::ApprovalRequest { target, .. }
            | Self::AgentEmit { target, .. }
            | Self::AgentMarkRead { target, .. }
            | Self::Send { target, .. }
            | Self::Wait { target }
            | Self::Close { target, .. }
            | Self::PaneSplit { target, .. }
            | Self::PaneAttach { target, .. }
            | Self::TabAttach { target, .. }
            | Self::PaneClose { target, .. }
            | Self::PaneDetach { target, .. }
            | Self::TabDetach { target, .. }
            | Self::TabClose { target, .. }
            | Self::Interrupt { target }
            | Self::Attach { target }
            | Self::AttachView { target, .. }
            | Self::AttachSnapshot { target, .. }
            | Self::Detach { target }
            | Self::Split { target, .. }
            | Self::Subscribe { target, .. }
            | Self::Key { target, .. }
            | Self::Resize { target, .. }
            | Self::Scroll { target, .. }
            | Self::ScrollAbsolute { target, .. }
            | Self::Search { target, .. }
            | Self::Mouse { target, .. }
            | Self::Paste { target, .. } => Some(target),
            Self::AgentList { target } | Self::Watch { target, .. } => target.as_deref(),
            _ => None,
        }
    }

    pub fn mutates(&self) -> bool {
        // Lease-scoped operations belong to one physical connection and
        // must never expose a media ticket through the command ledger.
        !matches!(
            self,
            Self::Status
                | Self::Policy
                | Self::DesktopLease
                | Self::List
                | Self::ListPage { .. }
                | Self::Groups
                | Self::RepoStatus
                | Self::FilesList { .. }
                | Self::GitStatus { .. }
                | Self::PanelCancel { .. }
                | Self::Layout
                | Self::Receipt { .. }
                | Self::Inspect { .. }
                | Self::Read { .. }
                | Self::Wait { .. }
                | Self::ReadResult { .. }
                | Self::ResultWait { .. }
                | Self::Watch { .. }
                | Self::ApprovalClaim { .. }
                | Self::AccessStatus
                | Self::AgentList { .. }
                | Self::FocusReport { .. }
                | Self::AttachView { .. }
                | Self::AttachSnapshot { .. }
                | Self::Subscribe { .. }
                | Self::Unsubscribe { .. }
                | Self::RenewMedia { .. }
                | Self::Search { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_and_identity_are_checked_separately() {
        let a = Hello {
            version: VERSION,
            env_id: "a".into(),
            instance_id: "i".into(),
        };
        let mut b = a.clone();
        b.version = 2;
        assert_eq!(a.verify(&b).unwrap_err().code, ErrorCode::ProtocolMismatch);
        assert_eq!(b.verify(&a).unwrap_err().code, ErrorCode::ProtocolMismatch);
        b.version = VERSION;
        b.version += 1;
        assert_eq!(a.verify(&b).unwrap_err().code, ErrorCode::ProtocolMismatch);
        b.version = VERSION;
        b.env_id = "b".into();
        assert_eq!(a.verify(&b).unwrap_err().code, ErrorCode::InstanceChanged);
    }

    #[test]
    fn reject_oversized_truncated_and_self_asserted_authority() {
        assert_eq!(
            receive::<Request>(&mut &u32::MAX.to_be_bytes()[..])
                .unwrap_err()
                .code,
            ErrorCode::ProtocolMismatch
        );
        let mut bytes = Vec::new();
        send(
            &mut bytes,
            &serde_json::json!({"request_id":"q","action":{"op":"list"},"owner":true}),
        )
        .unwrap();
        assert!(receive::<Request>(&mut bytes.as_slice()).is_err());
        bytes.pop();
        assert_eq!(
            receive::<Request>(&mut bytes.as_slice()).unwrap_err().code,
            ErrorCode::DeliveryUnknown
        );
    }
}

#[cfg(test)]
mod streams;
