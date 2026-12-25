//! The high octet selects a stream; the remaining three give the big-endian
//! body length. R1 bounded lengths always have a zero high octet.
use crate::{
    Budget, Hello, MAX_OBJECT, MediaHeader, MediaObject, MediaRequest, Result, snapshot_required,
};
use loom_core::{ErrorCode, LoomError};
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

pub const CONTROL_LIMIT: usize = 256 * 1024;
pub const MEDIA_LIMIT: usize = 1024 * 1024;
const CONTROL: u8 = 0x21;
const MEDIA_OPEN: u8 = 0x22;
const MEDIA_HEADER: u8 = 0x23;
const MEDIA_CHUNK: u8 = 0x24;
const OFFSET_BYTES: usize = 4;
const CHUNK: usize = MEDIA_LIMIT - OFFSET_BYTES;

pub enum Open {
    Control(Hello),
    Media(MediaRequest),
    Legacy,
}

fn malformed() -> LoomError {
    LoomError::new(ErrorCode::ProtocolMismatch, "invalid_frame")
}
fn disconnected(_: io::Error) -> LoomError {
    LoomError::new(ErrorCode::DeliveryUnknown, "connection_lost")
}

fn header(reader: &mut impl Read) -> Result<(u8, usize)> {
    let mut word = [0; 4];
    reader.read_exact(&mut word).map_err(disconnected)?;
    let kind = word[0];
    word[0] = 0;
    let len = u32::from_be_bytes(word) as usize;
    let max = match kind {
        0 => 512 * 1024,
        CONTROL | MEDIA_OPEN | MEDIA_HEADER => CONTROL_LIMIT,
        MEDIA_CHUNK => MEDIA_LIMIT,
        _ => return Err(malformed()),
    };
    if len == 0 || len > max {
        return Err(malformed());
    }
    Ok((kind, len))
}

fn prefix(kind: u8, len: usize) -> [u8; 4] {
    let mut word = (len as u32).to_be_bytes();
    word[0] = kind;
    word
}

// Bound serialization too. A large response must not allocate an unlimited
// staging Vec before the frame limit is enforced.
#[derive(Default)]
struct Body(Vec<u8>);
impl Write for Body {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        if chunk.len() > CONTROL_LIMIT - self.0.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(chunk);
        Ok(chunk.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(writer: &mut impl Write, kind: u8, value: &impl Serialize) -> Result<()> {
    let mut body = Body::default();
    serde_json::to_writer(&mut body, value).map_err(|_| malformed())?;
    writer
        .write_all(&prefix(kind, body.0.len()))
        .map_err(disconnected)?;
    writer.write_all(&body.0).map_err(disconnected)?;
    writer.flush().map_err(disconnected)
}

fn decode<T: DeserializeOwned>(reader: &mut impl Read, len: usize) -> Result<T> {
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).map_err(disconnected)?;
    serde_json::from_slice(&bytes).map_err(|_| malformed())
}

pub fn send(writer: &mut impl Write, value: &impl Serialize) -> Result<()> {
    encode(writer, CONTROL, value)
}
pub fn receive<T: DeserializeOwned>(reader: &mut impl Read) -> Result<T> {
    let (kind, len) = header(reader)?;
    if kind != CONTROL {
        return Err(malformed());
    }
    decode(reader, len)
}

pub fn receive_open(reader: &mut impl Read) -> Result<Open> {
    let (kind, len) = header(reader)?;
    match kind {
        CONTROL => decode(reader, len).map(Open::Control),
        MEDIA_OPEN => decode(reader, len).map(Open::Media),
        0 => {
            let _: Hello = decode(reader, len)?;
            Ok(Open::Legacy)
        }
        _ => Err(malformed()),
    }
}

pub fn reject_legacy(writer: &mut impl Write) -> Result<()> {
    encode(
        writer,
        0,
        &Result::<Hello>::Err(LoomError::new(
            ErrorCode::ProtocolMismatch,
            "control_version",
        )),
    )
}

pub fn send_media_open(writer: &mut impl Write, request: &MediaRequest) -> Result<()> {
    encode(writer, MEDIA_OPEN, request)
}
pub fn send_media_header(writer: &mut impl Write, value: &Result<MediaHeader>) -> Result<()> {
    encode(writer, MEDIA_HEADER, value)
}

pub fn send_chunks(
    writer: &mut impl Write,
    bytes: &[u8],
    mut live: impl FnMut() -> bool,
) -> Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_OBJECT {
        return Err(malformed());
    }
    for (index, chunk) in bytes.chunks(CHUNK).enumerate() {
        if !live() {
            return Err(LoomError::new(
                ErrorCode::ControlRevoked,
                "media_lease_lost",
            ));
        }
        let offset = (index * CHUNK) as u32;
        writer
            .write_all(&prefix(MEDIA_CHUNK, chunk.len() + OFFSET_BYTES))
            .map_err(disconnected)?;
        writer
            .write_all(&offset.to_be_bytes())
            .map_err(disconnected)?;
        writer.write_all(chunk).map_err(disconnected)?;
    }
    writer.flush().map_err(disconnected)
}

/// Only a complete, contiguous object can escape. Read chunks straight into
/// their reserved destination so a temporary second copy is never needed.
pub fn receive_object(
    reader: &mut impl Read,
    request: &MediaRequest,
    budget: &Budget,
) -> Result<MediaObject> {
    let (kind, len) = header(reader)?;
    if kind != MEDIA_HEADER {
        return Err(malformed());
    }
    let meta = decode::<Result<MediaHeader>>(reader, len)??;
    meta.verify(request)?;
    let charge = budget.reserve(meta.total)?;
    let mut data = vec![0; meta.total];
    for (index, chunk) in data.chunks_mut(CHUNK).enumerate() {
        let (kind, len) = header(reader).map_err(|_| snapshot_required())?;
        if kind != MEDIA_CHUNK || len != chunk.len() + OFFSET_BYTES {
            return Err(snapshot_required());
        }
        let mut offset = [0; OFFSET_BYTES];
        reader
            .read_exact(&mut offset)
            .map_err(|_| snapshot_required())?;
        if u32::from_be_bytes(offset) as usize != index * CHUNK {
            return Err(snapshot_required());
        }
        reader.read_exact(chunk).map_err(|_| snapshot_required())?;
    }
    Ok(MediaObject {
        header: meta,
        data,
        _charge: charge,
    })
}
