//! Signed whole-package updates. The current installation pins the release
//! key. Candidate bytes, including the file inventory, never select the key.
#![forbid(unsafe_code)]
use ed25519_dalek::{Signature, VerifyingKey};
use loom_core::{ErrorCode, LoomError};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};

#[cfg(windows)]
pub mod windows;

pub type Result<T> = std::result::Result<T, LoomError>;
pub const MANIFEST: &str = "loom-install.json";
pub const UPDATER: &str = "loomterm-updater.exe";
const REQUIRED: [&str; 8] = [
    "loomterm-desktop.exe",
    "loomterm-service.exe",
    "loomterm-handoff.exe",
    UPDATER,
    "OpenConsole.exe",
    "OpenConsoleProxy.dll",
    "conpty.dll",
    "bin/loomterm.exe",
];
const ALIAS: &str = "bin/ltm.exe";

fn invalid() -> LoomError {
    LoomError::new(ErrorCode::Conflict, "invalid_package")
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: Version,
    pub files: BTreeMap<String, String>,
}

fn is_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn parse(bytes: &[u8]) -> Result<Manifest> {
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if REQUIRED.iter().any(|p| !m.files.contains_key(*p))
        || m.files
            .iter()
            .any(|(p, h)| (!REQUIRED.contains(&p.as_str()) && p != ALIAS) || !is_digest(h))
    {
        return Err(invalid());
    }
    Ok(m)
}

fn plain(path: &Path) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    if meta.is_symlink() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(meta)
}

pub fn digest(path: &Path) -> io::Result<String> {
    if !plain(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut input = fs::File::open(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut input, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn small(path: &Path) -> Result<Vec<u8>> {
    let meta = plain(path).map_err(|_| invalid())?;
    if !meta.is_file() || meta.len() > 16384 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(16385).read_to_end(&mut bytes))
        .map_err(|_| invalid())?;
    if bytes.len() > 16384 {
        return Err(invalid());
    }
    Ok(bytes)
}

impl Manifest {
    pub fn installed(root: &Path) -> Result<Self> {
        parse(&small(&root.join(MANIFEST))?)
    }
    pub fn verify(&self, dir: &Path) -> Result<()> {
        if !plain(&dir.join("bin")).is_ok_and(|m| m.is_dir())
            || Self::installed(dir)? != *self
            || dir.join(ALIAS).try_exists().map_err(|_| invalid())?
                != self.files.contains_key(ALIAS)
        {
            return Err(invalid());
        }
        for (path, expected) in &self.files {
            if digest(&dir.join(path)).ok().as_ref() != Some(expected) {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub fn candidate(&self, root: &Path, package: &Path) -> Result<(Self, String)> {
        let key = small(&root.join("loom-release.pub"))?;
        let key = VerifyingKey::from_bytes(key.as_slice().try_into().map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        let sig = Signature::from_slice(&small(&package.join("loom-install.sig"))?)
            .map_err(|_| invalid())?;
        let bytes = small(&package.join(MANIFEST))?;
        key.verify_strict(&bytes, &sig).map_err(|_| invalid())?;
        let next = parse(&bytes)?;
        // Build metadata does not grant permission to reinstall or downgrade.
        if !next.version.cmp_precedence(&self.version).is_gt()
            || next.files.keys().ne(self.files.keys())
        {
            return Err(invalid());
        }
        next.verify(package)?;
        // Pin the exact signed bytes across the later copy and rename.
        Ok((next, format!("{:x}", Sha256::digest(bytes))))
    }
}

/// Guidance for channels that do not perform in-place replacements.
/// The caller obtains the release URL and hash from trusted release metadata.
#[derive(Clone, Debug, Serialize)]
pub struct Download {
    pub version: Version,
    pub url: String,
    pub sha256: String,
}
impl Download {
    pub fn available(&self, current: &Version) -> Result<bool> {
        if !self.url.starts_with("https://") || !is_digest(&self.sha256) {
            return Err(invalid());
        }
        Ok(self.version.cmp_precedence(current).is_gt())
    }
    pub fn verify(&self, file: &Path) -> Result<()> {
        if digest(file).ok().as_ref() != Some(&self.sha256) {
            return Err(invalid());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
