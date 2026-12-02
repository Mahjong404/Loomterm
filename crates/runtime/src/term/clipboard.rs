//! Kitty clipboard packet parsing and framing. The host handles clipboard access.

use base64_simd::STANDARD;
use serde::{Deserialize, Serialize};

/// The longest body kept: a 4096-byte chunk and its keys.
pub const BODY: usize = 8192;

/// The most bytes one answer carries, before base64.
const CHUNK: usize = 4096;

/// The type that lists what the clipboard holds.
pub const LIST: &str = ".";

/// Which clipboard a packet names, `loc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Place {
    Clipboard,
    Primary,
}

/// A program's password and name, `pw` and `name`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Pass {
    pub word: String,
    pub name: String,
}

/// A read: its types, place, id and pass.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Read {
    pub place: Place,
    pub mimes: Vec<String>,
    pub id: String,
    pub pass: Option<Pass>,
}

/// One OSC 5522 packet, as the tap reads it.
#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Packet {
    Read(Read),
    Write {
        place: Place,
        id: String,
    },
    /// A type's chunk of base64; no type ends the write.
    Data {
        mime: Option<String>,
        payload: Vec<u8>,
    },
    Alias {
        mime: String,
        aliases: Vec<String>,
    },
    /// A write's packet breaking a rule; it fails the write.
    Broken,
}

/// The packet a body past `5522;` holds, if any.
pub fn read(body: &[u8]) -> Option<Packet> {
    let (meta, payload) = match body.iter().position(|&byte| byte == b';') {
        Some(at) => (&body[..at], &body[at + 1..]),
        None => (body, &b""[..]),
    };
    let kind = kind(meta);
    let writes = matches!(kind.as_deref(), Some("wdata" | "walias"));
    let keys = match keys(meta) {
        Ok(keys) => keys,
        Err(reason) => {
            log::warn!("pty: OSC 5522 {reason}");
            return writes.then_some(Packet::Broken);
        }
    };
    let decoded = |key| value(&keys, key).map(text).transpose();
    let packet = (|| -> Result<Option<Packet>, String> {
        let place = match value(&keys, "loc") {
            Some("primary") => Place::Primary,
            _ => Place::Clipboard,
        };
        let id = value(&keys, "id").map_or_else(String::new, sanitized);
        Ok(Some(match kind.as_deref() {
            Some("read") => {
                let pass = match (decoded("pw")?, decoded("name")?) {
                    (Some(word), Some(name)) if !word.is_empty() && !name.is_empty() => {
                        Some(Pass { word, name })
                    }
                    _ => None,
                };
                let mimes = words(&text(payload)?);
                Packet::Read(Read {
                    place,
                    mimes,
                    id,
                    pass,
                })
            }
            Some("write") => Packet::Write { place, id },
            Some("wdata") => Packet::Data {
                mime: decoded("mime")?.filter(|mime| !mime.is_empty()),
                payload: payload.to_vec(),
            },
            Some("walias") => {
                let mime = decoded("mime")?.filter(|mime| !mime.is_empty());
                let mime = mime.ok_or("an alias names no type")?;
                let aliases = words(&text(payload)?);
                Packet::Alias { mime, aliases }
            }
            other => {
                log::debug!("pty: OSC 5522 of type {other:?} passed by");
                return Ok(None);
            }
        }))
    })();
    packet.unwrap_or_else(|reason| {
        log::warn!("pty: OSC 5522 {reason}");
        writes.then_some(Packet::Broken)
    })
}

/// A packet past the bound fails a write, unless reading.
pub fn long(body: &[u8]) -> Option<Packet> {
    let meta = body.split(|&byte| byte == b';').next().unwrap_or_default();
    (kind(meta).as_deref() != Some("read")).then_some(Packet::Broken)
}

/// Its type, read though another pair is malformed.
fn kind(meta: &[u8]) -> Option<String> {
    let pairs = meta.split(|&byte| byte == b':');
    let kind = pairs
        .filter_map(|pair| pair.strip_prefix(b"type="))
        .next_back()?;
    Some(String::from_utf8_lossy(kind).into_owned())
}

/// Its `key=value` pairs, joined by `:`.
fn keys(meta: &[u8]) -> Result<Vec<(String, String)>, String> {
    let meta = std::str::from_utf8(meta).map_err(|_| "keys are not UTF-8".to_string())?;
    meta.split(':')
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) => Ok((key.to_string(), value.to_string())),
            None => Err(format!("{pair:?} is no key=value")),
        })
        .collect()
}

fn value<'a>(keys: &'a [(String, String)], key: &str) -> Option<&'a str> {
    keys.iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

/// Padded base64 of UTF-8 text, as the spec asks.
fn text(encoded: impl AsRef<[u8]>) -> Result<String, String> {
    let bytes = STANDARD
        .decode_to_vec(encoded.as_ref())
        .map_err(|error| format!("holds no padded base64: {error}"))?;
    String::from_utf8(bytes).map_err(|_| "holds no UTF-8".to_string())
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

/// An id keeps only kitty's characters.
fn sanitized(id: &str) -> String {
    let kept = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '.');
    id.chars().filter(kept).collect()
}

/// One answer: type, status, keys, then `payload` in base64.
pub fn answer(kind: &str, status: &str, keys: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
    let mut text = format!("\x1b]5522;type={kind}:status={status}");
    for (key, value) in keys.iter().filter(|(_, value)| !value.is_empty()) {
        text.push_str(&format!(":{key}={value}"));
    }
    if !payload.is_empty() {
        text.push(';');
        text.push_str(&STANDARD.encode_to_string(payload));
    }
    text.push_str("\x1b\\");
    text.into_bytes()
}

/// A read's answers: OK, each type's data in chunks, DONE.
pub fn answers(read: &Read, found: &[(String, Vec<u8>)], pass: &str) -> Vec<u8> {
    bounded_answers(read, found, pass, usize::MAX, usize::MAX).expect("unbounded clipboard reply")
}

/// Encodes a complete reply within the transport limits, including encoded headers.
pub fn bounded_answers(
    read: &Read,
    found: &[(String, Vec<u8>)],
    pass: &str,
    frame_limit: usize,
    reply_limit: usize,
) -> Option<Vec<u8>> {
    let pass = match pass {
        "" => String::new(),
        pass => STANDARD.encode_to_string(pass),
    };
    let place = match read.place {
        Place::Primary => "primary",
        Place::Clipboard => "",
    };
    let id = read.id.as_str();
    let mut out = Vec::new();
    let mut append = |packet: Vec<u8>| {
        if packet.len() > frame_limit || packet.len() > reply_limit - out.len() {
            return None;
        }
        out.extend(packet);
        Some(())
    };
    append(answer(
        "read",
        "OK",
        &[("loc", place), ("id", id), ("pw", &pass)],
        b"",
    ))?;
    for (mime, data) in found {
        let mime = STANDARD.encode_to_string(mime);
        let keys = [("id", id), ("mime", mime.as_str()), ("pw", &pass)];
        let header = answer("read", "DATA", &keys, b"");
        if data.is_empty() {
            append(header)?;
            continue;
        }
        // Nonempty frames add a separator followed by padded base64.
        let chunk_size = frame_limit.checked_sub(header.len() + 1)? / 4 * 3;
        if chunk_size == 0 {
            return None;
        }
        for chunk in data.chunks(chunk_size.min(CHUNK)) {
            append(answer("read", "DATA", &keys, chunk))?;
        }
    }
    append(answer("read", "DONE", &[("id", id), ("pw", &pass)], b""))?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_id_reduces_the_data_chunk_without_splitting_control_frames() {
        let read = Read {
            place: Place::Clipboard,
            mimes: vec!["text/plain".into()],
            id: "a".repeat(4000),
            pass: None,
        };
        let found = [("text/plain".into(), vec![b'x'; CHUNK * 2])];
        let limit = 8192;
        let reply = bounded_answers(&read, &found, "", limit, 64 * 1024).unwrap();
        let reply = String::from_utf8(reply).unwrap();
        let frames: Vec<_> = reply.split_terminator("\x1b\\").collect();
        assert!(frames.len() > 4);
        assert!(frames.iter().all(|frame| frame.len() + 2 <= limit));
        let decoded: Vec<_> = frames[1..frames.len() - 1]
            .iter()
            .flat_map(|frame| {
                STANDARD
                    .decode_to_vec(frame.rsplit_once(';').unwrap().1)
                    .unwrap()
            })
            .collect();
        assert_eq!(decoded, found[0].1);
        assert!(bounded_answers(&read, &found, "", limit, reply.len() - 1).is_none());
    }
}
