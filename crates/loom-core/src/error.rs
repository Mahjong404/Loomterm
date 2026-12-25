use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum ErrorCode {
    NotFound,
    Ambiguous,
    InstanceChanged,
    AccessDenied,
    ControlRevoked,
    Conflict,
    ProviderUnavailable,
    ProviderStopping,
    StartUnknown,
    Busy,
    WaitTimeout,
    DeliveryUnknown,
    CursorExpired,
    ResultExpired,
    StorageFault,
    PolicyReloadFailed,
    ProtocolMismatch,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoomError {
    pub code: ErrorCode,
    pub target: Option<String>,
    pub request_id: Option<String>,
    #[serde(
        serialize_with = "serialize_detail",
        deserialize_with = "deserialize_detail"
    )]
    pub detail: String,
}

fn valid(detail: &str) -> bool {
    detail.starts_with(|c: char| c.is_ascii_lowercase())
        && detail
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn serialize_detail<S: Serializer>(detail: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if !valid(detail) {
        return Err(serde::ser::Error::custom("invalid_reason_code"));
    }
    serializer.serialize_str(detail)
}

fn deserialize_detail<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let text = String::deserialize(d)?;
    if !valid(&text) {
        return Err(serde::de::Error::custom("invalid_reason_code"));
    }
    Ok(text)
}

impl LoomError {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            target: None,
            request_id: None,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for LoomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = if valid(&self.detail) {
            &self.detail
        } else {
            "invalid_reason_code"
        };
        write!(f, "{:?} {}", self.code, reason)
    }
}
impl std::error::Error for LoomError {}
