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
pub const VERSION: u32 = 2;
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Status,
    Policy,
    List,
    Groups,
    Receipt {
        id: String,
    },
    Inspect {
        target: String,
    },
    New {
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
        target: String,
    },
    TabDetach {
        target: String,
    },
    TabClose {
        target: String,
    },
    Interrupt {
        target: String,
    },
    Attach {
        target: String,
    },
    Detach {
        target: String,
    },
    Split {
        target: String,
        other: String,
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
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Inspect { target }
            | Self::Read { target }
            | Self::Send { target, .. }
            | Self::Wait { target }
            | Self::Close { target, .. }
            | Self::PaneDetach { target }
            | Self::TabDetach { target }
            | Self::TabClose { target }
            | Self::Interrupt { target }
            | Self::Attach { target }
            | Self::Detach { target }
            | Self::Split { target, .. }
            | Self::Subscribe { target, .. }
            | Self::Key { target, .. }
            | Self::Resize { target, .. }
            | Self::Scroll { target, .. }
            | Self::Paste { target, .. } => Some(target),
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
                | Self::List
                | Self::Groups
                | Self::Layout
                | Self::Receipt { .. }
                | Self::Inspect { .. }
                | Self::Read { .. }
                | Self::Wait { .. }
                | Self::Subscribe { .. }
                | Self::Unsubscribe { .. }
                | Self::RenewMedia { .. }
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
