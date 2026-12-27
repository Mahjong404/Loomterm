use super::{
    Result, SafeStore, atomic,
    paths::{Writer, exists},
};
use loom_core::{ErrorCode, LoomError, Policy, PolicyDiff};
use sha2::{Digest, Sha256};
use std::path::Path;

const POLICY: &str = "policy.toml";
const LIMIT: usize = 1024 * 1024;

pub(super) struct Snapshot {
    pub policy: Policy,
    pub error: Option<LoomError>,
    rev: u64,
    auth: u64,
    hash: Option<[u8; 32]>,
}

fn invalid() -> LoomError {
    LoomError::new(ErrorCode::PolicyReloadFailed, "policy_invalid")
}

fn read(root: &Path) -> Result<(Policy, [u8; 32])> {
    let bytes = atomic::bytes(&root.join(POLICY), LIMIT)
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    let policy: Policy = toml::from_str(std::str::from_utf8(&bytes).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    policy.validate().map_err(|_| invalid())?;
    Ok((policy, Sha256::digest(bytes).into()))
}

pub(super) fn initialize(writer: &Writer) -> Result<()> {
    if !exists(&writer.root.join(POLICY))? {
        let text = toml::to_string(&Policy::default()).map_err(|_| invalid())?;
        atomic::replace(writer, POLICY, text.as_bytes(), true, |_| Ok(()))?;
    }
    Ok(())
}

impl Snapshot {
    pub fn load(root: &Path) -> Self {
        let (policy, hash, error) = match read(root) {
            Ok((policy, hash)) => (policy, Some(hash), None),
            Err(error) => (Policy::restricted(), None, Some(error)),
        };
        Self {
            policy,
            hash,
            error,
            rev: 1,
            auth: 1,
        }
    }

    fn update(&mut self, new: Policy, hash: [u8; 32]) -> bool {
        let diff = PolicyDiff::between(&self.policy, &new);
        self.rev += u64::from(diff.policy_changed);
        self.auth += u64::from(diff.auth_changed);
        self.policy = new;
        self.hash = Some(hash);
        self.error = None;
        diff.policy_changed
    }
}

impl SafeStore {
    pub fn policy(&self) -> &Policy {
        &self.snapshot.policy
    }
    pub fn policy_error(&self) -> Option<&LoomError> {
        self.snapshot.error.as_ref()
    }
    pub fn policy_rev(&self) -> u64 {
        self.snapshot.rev
    }
    pub fn auth_epoch(&self) -> u64 {
        self.snapshot.auth
    }

    /// A parse error does not invalidate the last working authorization snapshot.
    pub fn reload_policy(&mut self) -> Result<bool> {
        self.writable()?;
        match read(&self.writer.root) {
            Ok((policy, hash)) => Ok(self.snapshot.update(policy, hash)),
            Err(error) => {
                self.snapshot.error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Both live and offline management write through the current locked store.
    /// A malformed draft can only be repaired by an explicit external edit.
    pub fn save_policy(&mut self, expected_rev: u64, policy: &Policy) -> Result<()> {
        self.writable()?;
        policy.validate().map_err(|_| invalid())?;
        if self.snapshot.error.is_some() {
            return Err(invalid());
        }
        let text = toml::to_string(policy).map_err(|_| invalid())?;
        let result = atomic::replace(&self.writer, POLICY, text.as_bytes(), false, |_| {
            self.check_environment()?;
            let (_, hash) = read(&self.writer.root)?;
            if self.snapshot.rev != expected_rev || self.snapshot.hash != Some(hash) {
                return Err(LoomError::new(ErrorCode::Conflict, "policy_changed"));
            }
            Ok(())
        });
        self.observe(result)?;
        self.snapshot
            .update(policy.clone(), Sha256::digest(text).into());
        Ok(())
    }
}
