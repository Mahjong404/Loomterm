//! Provisional R1 control protocol. Each connection carries one operation after negotiation.
#![forbid(unsafe_code)]

use loom_core::{ErrorCode, LoomError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{Read, Write},
    path::PathBuf,
};

pub type Result<T> = std::result::Result<T, LoomError>;
pub type Response = Result<serde_json::Value>;
pub const VERSION: u32 = 1;
pub const RESULT_LIMIT: usize = 32;
pub const RESULT_SECS: u64 = 30;
const MAX_FRAME: usize = 512 * 1024;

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
}

impl Action {
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Inspect { target }
            | Self::Read { target }
            | Self::Send { target, .. }
            | Self::Wait { target }
            | Self::Close { target, .. } => Some(target),
            _ => None,
        }
    }

    pub fn mutates(&self) -> bool {
        matches!(
            self,
            Self::New { .. } | Self::Send { .. } | Self::Close { .. } | Self::StopIfIdle
        )
    }
}

fn malformed() -> LoomError {
    LoomError::new(ErrorCode::ProtocolMismatch, "invalid_frame")
}
fn disconnected(_: std::io::Error) -> LoomError {
    LoomError::new(ErrorCode::DeliveryUnknown, "control_disconnected")
}

pub fn send(writer: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|_| malformed())?;
    if bytes.len() > MAX_FRAME {
        return Err(malformed());
    }
    writer
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .map_err(disconnected)?;
    writer.write_all(&bytes).map_err(disconnected)?;
    writer.flush().map_err(disconnected)
}

pub fn receive<T: DeserializeOwned>(reader: &mut impl Read) -> Result<T> {
    let mut header = [0; 4];
    reader.read_exact(&mut header).map_err(disconnected)?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(malformed());
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).map_err(disconnected)?;
    serde_json::from_slice(&body).map_err(|_| malformed())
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
