use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnvIdentity {
    pub env_id: String,
    pub path_hash: [u8; 16],
    pub volume_fingerprint: String,
    pub last_known_path: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileCommitHeader {
    pub schema_version: u32,
    pub env_id: String,
    pub file_epoch: u64,
    pub write_nonce: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InstanceIdentity {
    pub instance_id: String,
    pub host_id: String,
    pub mode: ProviderMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderMode {
    Local,
    Service,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OldPath {
    SameEnvironment,
    /// Positive evidence of removal. An inaccessible mount is Unknown.
    Missing,
    OtherEnvironment,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Relocation {
    Unchanged,
    Moved,
    Copy,
    Ambiguous,
}

/// Both paths must already be canonical. Neither a volume nor a hash change
/// is evidence of a copy. Copy still requires confirmation before rekeying.
pub fn relocation(saved: &EnvIdentity, current: &Path, old: OldPath) -> Relocation {
    if saved.last_known_path == current {
        return Relocation::Unchanged;
    }
    match old {
        OldPath::SameEnvironment => Relocation::Copy,
        OldPath::Missing => Relocation::Moved,
        OldPath::Unknown | OldPath::OtherEnvironment => Relocation::Ambiguous,
    }
}
