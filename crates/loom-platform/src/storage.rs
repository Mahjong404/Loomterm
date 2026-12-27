//! Environment discovery is observational. Only an explicit launch or
//! administrative operation may initialize a root or complete a transaction.
use loom_core::{EnvIdentity, ErrorCode, LoomError, Policy, Relocation, Workspace};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

mod atomic;
mod paths;
mod policy;
#[cfg(test)]
mod tests;
mod transaction;

use atomic::{Document, document};
pub use paths::{StartupGuard, endpoint, resolve_root};
use paths::{Writer, exists, locate};
use transaction::Transaction;

const META: &str = "env.meta.json";
const WORKSPACE: &str = "workspace.json";
const JOURNAL: &str = ".identity.pending";
type Result<T> = std::result::Result<T, LoomError>;

fn fault(detail: &str) -> LoomError {
    LoomError::new(ErrorCode::StorageFault, detail)
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Environment {
    identity: EnvIdentity,
    host_id: String,
    // References only. Never put credential material in the redo record.
    credential_refs: Vec<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    workspace: Workspace,
    running_instance: Option<String>,
}

#[derive(Debug)]
pub struct Probe {
    pub identity: EnvIdentity,
    /// Another process owns the writer lock. Only a handshake proves readiness.
    pub active: bool,
    pub interrupted: bool,
    pub running_instance: Option<String>,
    pub policy: Policy,
    pub policy_error: Option<LoomError>,
}

type Pair = (Document<Environment>, Document<Layout>);

fn load(root: &Path) -> Result<Option<Pair>> {
    let Some(env) = document::<Environment>(root, META)? else {
        if exists(&root.join(WORKSPACE))? {
            return Err(fault("environment_missing"));
        }
        return Ok(None);
    };
    let layout = document::<Layout>(root, WORKSPACE)?.ok_or_else(|| fault("workspace_missing"))?;
    if env.header.env_id != layout.header.env_id
        || env.header.env_id != env.value.identity.env_id
        || Uuid::parse_str(&env.value.host_id).is_err()
    {
        return Err(fault("mixed_environment_identity"));
    }
    Ok(Some((env, layout)))
}

#[derive(Clone, Copy, PartialEq)]
enum Intent {
    Open,
    Copy,
    Move,
}

fn classify(root: &Path, saved: &EnvIdentity, intent: Intent) -> Result<EnvIdentity> {
    let movement = paths::movement(saved, root)?;
    match (movement, intent) {
        (Relocation::Unchanged, Intent::Open)
        | (Relocation::Moved, Intent::Open | Intent::Move)
        | (Relocation::Copy, Intent::Copy)
        | (Relocation::Ambiguous, Intent::Move | Intent::Copy) => {
            paths::identity(root, saved.env_id.clone())
        }
        (Relocation::Copy, _) => Err(LoomError::new(
            ErrorCode::Ambiguous,
            "copy_confirmation_required",
        )),
        (Relocation::Ambiguous, _) => {
            Err(LoomError::new(ErrorCode::Ambiguous, "relocation_ambiguous"))
        }
        _ => Err(LoomError::new(
            ErrorCode::Conflict,
            "relocation_not_applicable",
        )),
    }
}

/// Absence, inaccessible state, unconfirmed copies, interrupted startup and a
/// cleanly stopped provider remain distinguishable. Never complete a redo here.
pub fn probe(root: &Path) -> Result<Option<Probe>> {
    let Some(root) = locate(root, false)? else {
        return Ok(None);
    };
    if exists(&root.join(JOURNAL))? {
        return Err(LoomError::new(ErrorCode::StartUnknown, "identity_pending"));
    }
    let active = paths::active(&root)?;
    // A concurrent first commit may have appeared between the two file reads.
    let documents = load(&root);
    if exists(&root.join(JOURNAL))? || active != paths::active(&root)? {
        return Err(LoomError::new(
            ErrorCode::StartUnknown,
            "provider_transition",
        ));
    }
    let Some((env, layout)) = documents? else {
        if active {
            return Err(LoomError::new(
                ErrorCode::StartUnknown,
                "initializing_environment",
            ));
        }
        return Ok(None);
    };
    let identity = classify(&root, &env.value.identity, Intent::Open)?;
    let snapshot = policy::Snapshot::load(&root);
    if exists(&root.join(JOURNAL))? || active != paths::active(&root)? {
        return Err(LoomError::new(
            ErrorCode::StartUnknown,
            "provider_transition",
        ));
    }
    let running_instance = layout.value.running_instance;
    Ok(Some(Probe {
        identity,
        active,
        interrupted: !active && running_instance.is_some(),
        running_instance,
        policy: snapshot.policy,
        policy_error: snapshot.error,
    }))
}

/// The provider keeps this value alive until after listener shutdown and
/// successful final persistence. Drop never clears crash evidence.
pub struct SafeStore {
    writer: Writer,
    env: Document<Environment>,
    layout: Document<Layout>,
    snapshot: policy::Snapshot,
    failed: bool,
}

impl SafeStore {
    pub fn open(root: &Path) -> Result<Self> {
        Self::start(root, Intent::Open)
    }

    pub fn confirm_copy(root: &Path) -> Result<Self> {
        Self::start(root, Intent::Copy)
    }

    pub fn confirm_move(root: &Path) -> Result<Self> {
        Self::start(root, Intent::Move)
    }

    /// Cold-start path only, with the startup mutex held by the caller.
    pub fn recover(root: &Path) -> Result<()> {
        if let Some(root) = locate(root, false)?
            && exists(&root.join(JOURNAL))?
        {
            Transaction::recover(&Writer::acquire(root)?)?;
        }
        Ok(())
    }

    fn start(path: &Path, intent: Intent) -> Result<Self> {
        let root =
            locate(path, intent == Intent::Open)?.ok_or_else(|| fault("data_root_missing"))?;
        let writer = Writer::acquire(root)?;
        let root = &writer.root;
        Transaction::recover(&writer)?;
        let (env, layout) = match load(root)? {
            None if intent == Intent::Open => {
                policy::initialize(&writer)?;
                Transaction::begin(&writer, None)?.finish(&writer)?;
                load(root)?.ok_or_else(|| fault("initialization_incomplete"))?
            }
            None => return Err(fault("environment_missing")),
            Some((env, layout)) => {
                let identity = classify(root, &env.value.identity, intent)?;
                if intent == Intent::Copy {
                    Transaction::begin(&writer, Some((&env, &layout)))?.finish(&writer)?;
                    load(root)?.ok_or_else(|| fault("copy_incomplete"))?
                } else {
                    let mut env = env;
                    if env.value.identity != identity {
                        let mut value = env.value.clone();
                        value.identity = identity;
                        let next = atomic::next(Some(&env.header), &env.header.env_id, value)?;
                        atomic::commit(&writer, META, Some(&env.header), &next)?;
                        env = next;
                    }
                    (env, layout)
                }
            }
        };
        let snapshot = policy::Snapshot::load(root);
        Ok(Self {
            writer,
            env,
            layout,
            snapshot,
            failed: false,
        })
    }

    pub fn identity(&self) -> &EnvIdentity {
        &self.env.value.identity
    }
    pub fn host_id(&self) -> &str {
        &self.env.value.host_id
    }
    pub fn workspace(&self) -> &Workspace {
        &self.layout.value.workspace
    }
    pub fn running_instance(&self) -> Option<&str> {
        self.layout.value.running_instance.as_deref()
    }
    pub fn is_faulted(&self) -> bool {
        self.failed
    }

    fn observe<T>(&mut self, result: Result<T>) -> Result<T> {
        if result
            .as_ref()
            .is_err_and(|e| e.code == ErrorCode::StorageFault)
        {
            self.failed = true;
        }
        result
    }

    fn writable(&mut self) -> Result<()> {
        if self.failed {
            return Err(fault("storage_read_only"));
        }
        self.observe(self.writer.check())
    }

    // A replaced environment must not receive a layout or policy update from
    // the previous writer, even if the workspace header is still unchanged.
    fn check_environment(&self) -> Result<()> {
        let disk = document::<Environment>(&self.writer.root, META)
            .map_err(|_| fault("environment_read_failed"))?
            .ok_or_else(|| fault("environment_missing"))?;
        if disk.header != self.env.header || disk.value.identity.env_id != self.env.header.env_id {
            return Err(fault("file_commit_conflict"));
        }
        Ok(())
    }

    fn commit_layout(&mut self, value: Layout) -> Result<()> {
        self.writable()?;
        let next = self.observe(atomic::next(
            Some(&self.layout.header),
            &self.env.header.env_id,
            value,
        ))?;
        self.observe(atomic::commit_checked(
            &self.writer,
            WORKSPACE,
            Some(&self.layout.header),
            &next,
            || self.check_environment(),
        ))?;
        self.layout = next;
        Ok(())
    }

    pub fn save_workspace(&mut self, workspace: &Workspace) -> Result<()> {
        workspace
            .validate()
            .map_err(|_| LoomError::new(ErrorCode::Conflict, "invalid_workspace"))?;
        self.commit_layout(Layout {
            workspace: workspace.clone(),
            running_instance: self.layout.value.running_instance.clone(),
        })
    }

    pub fn mark_running(&mut self, instance_id: &str) -> Result<()> {
        if instance_id.is_empty() {
            return Err(LoomError::new(ErrorCode::Conflict, "empty_instance_id"));
        }
        self.commit_layout(Layout {
            running_instance: Some(instance_id.to_owned()),
            ..self.layout.value.clone()
        })
    }

    /// A retry is allowed only against the exact commit we still hold.
    /// A directory replacement or conflicting external edit remains a fault.
    pub fn retry_workspace(&mut self, workspace: &Workspace) -> Result<()> {
        self.writer.check()?;
        let (env, layout) = load(&self.writer.root)?.ok_or_else(|| fault("environment_missing"))?;
        if env.header != self.env.header || layout.header != self.layout.header {
            return Err(fault("file_commit_conflict"));
        }
        self.failed = false;
        self.save_workspace(workspace)
    }

    pub fn mark_stopped(&mut self) -> Result<()> {
        self.commit_layout(Layout {
            running_instance: None,
            ..self.layout.value.clone()
        })
    }
}

/// An independent local management host enrolls itself before CLI bootstrap.
/// Neither a protocol message nor an environment variable can enroll an owner.
pub fn launcher(root: &Path) -> Result<crate::ipc::ProcessIdentity> {
    let missing = || LoomError::new(ErrorCode::AccessDenied, "unregistered_launcher");
    let root = locate(root, false)?.ok_or_else(missing)?;
    atomic::decode::<crate::ipc::ProcessIdentity>(&root.join(".owner.json"), 4096)?
        .filter(crate::ipc::ProcessIdentity::is_live)
        .ok_or_else(missing)
}

/// Discovery can precede metadata initialization. In particular, a freshly
/// enrolled Local environment must never spawn a Service to read its policy.
pub fn offline_policy(root: &Path) -> Result<(Policy, Option<LoomError>)> {
    if let Some(root) = locate(root, false)?
        && exists(&root.join("policy.toml"))?
    {
        let snapshot = policy::Snapshot::load(&root);
        Ok((snapshot.policy, snapshot.error))
    } else {
        Ok((Policy::default(), None))
    }
}
