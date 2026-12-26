use crate::{ErrorCode, ProviderMode, TerminalId};
use serde::{Deserialize, Serialize};

// No field-level serde defaults. A partial edit cannot silently grant access.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub schema_version: u32,
    pub provider: ProviderPolicy,
    pub access: AccessPolicy,
    pub service_ui: ServiceUiPolicy,
    pub recovery: RecoveryPolicy,
    pub storage: StoragePolicy,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPolicy {
    pub mode: ProviderMode,
    pub idle_exit_secs: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessPolicy {
    pub cli_workspace_api: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceUiPolicy {
    pub show_tray_icon: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryPolicy {
    pub restore_workspace_layout: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoragePolicy {
    pub strategy: StorageStrategy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageStrategy {
    System,
    Safe,
    Portable,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            schema_version: 1,
            provider: ProviderPolicy {
                mode: ProviderMode::Service,
                idle_exit_secs: 60,
            },
            access: AccessPolicy {
                cli_workspace_api: true,
            },
            service_ui: ServiceUiPolicy {
                show_tray_icon: false,
            },
            recovery: RecoveryPolicy {
                restore_workspace_layout: true,
            },
            storage: StoragePolicy {
                strategy: StorageStrategy::System,
            },
        }
    }
}

impl Policy {
    pub fn restricted() -> Self {
        Self {
            access: AccessPolicy {
                cli_workspace_api: false,
            },
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<(), ErrorCode> {
        if self.schema_version != 1
            || self.provider.idle_exit_secs == 0
            || self.storage.strategy != StorageStrategy::System
        {
            Err(ErrorCode::PolicyReloadFailed)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PolicyDiff {
    pub policy_changed: bool,
    pub auth_changed: bool,
}

impl PolicyDiff {
    pub fn between(old: &Policy, new: &Policy) -> Self {
        Self {
            policy_changed: old != new,
            auth_changed: old.access != new.access,
        }
    }
}

/// Constructed from server-side evidence only. Never deserialize a peer's role.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Principal {
    Owner,
    TerminalPrincipal(TerminalId),
    UnknownPrincipal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access<'a> {
    ControlPlane,
    Workspace,
    /// Only for @current after the provider has resolved the actual target.
    Current(&'a str),
    AgentEmit(&'a str),
}

impl Principal {
    pub fn allows(&self, action: Access<'_>, policy: &Policy) -> bool {
        if action == Access::ControlPlane {
            return matches!(self, Self::Owner);
        }
        if !policy.access.cli_workspace_api || policy.validate().is_err() {
            return false;
        }
        match (self, action) {
            (Self::Owner, _) => true,
            (Self::TerminalPrincipal(origin), Access::Current(id) | Access::AgentEmit(id)) => {
                !id.is_empty() && origin == id
            }
            _ => false,
        }
    }
}
