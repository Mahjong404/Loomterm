use std::{
    io::{self, Read, Write},
    path::PathBuf,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

const MAX_FRAME: usize = 64 * 1024;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Status,
    Stop,
    Create { cwd: PathBuf, program: Vec<String> },
    Inspect { terminal: String },
    Close { terminal: String },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Instance {
    pub(crate) id: String,
    pub(crate) pid: u32,
    pub(crate) lifecycle: Lifecycle,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Lifecycle {
    Independent,
    HostManaged,
    HostManagedKillOnClose,
    Unknown,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Ready,
    Stopping,
    Stopped,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(crate) enum TerminalState {
    Running,
    Stopping,
    Exited { code: Option<i32> },
    Stopped,
    Failed { message: String },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct TerminalStatus {
    pub(crate) terminal: String,
    pub(crate) pid: u32,
    pub(crate) state: TerminalState,
    pub(crate) title: String,
    pub(crate) cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) screen: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub(crate) enum Reply {
    Status { phase: Phase, terminals: usize },
    Terminal { status: TerminalStatus },
    Error { message: String },
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Response {
    pub(crate) instance: Instance,
    #[serde(flatten)]
    pub(crate) reply: Reply,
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
    let payload = serde_json::to_vec(value)?;
    if payload.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "message exceeds 64 KiB",
        ));
    }
    stream.write_all(&(payload.len() as u32).to_be_bytes())?;
    stream.write_all(&payload)
}

#[cfg(test)]
mod tests {
    use super::*;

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
