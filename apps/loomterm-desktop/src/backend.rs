use loom_api::{
    ApprovalDecision, CreateTerminal, CreatedTerminal, Placement, PolicySnapshot, TerminalView,
    ViewKey, WorkspaceAdmin, WorkspaceRead,
};
use loom_client::RemoteBackend;
use loom_core::{
    AgentStateRecord, ErrorCode, LoomError, PaneId, Policy, ProviderMode, RepositoryGroup,
    Workspace,
};
use loom_platform::{offline_policy, probe};
use loom_protocol::{Action, Response, Result};
use loom_provider::LocalBackend;
use loom_ui::UiTerminalView;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[cfg(test)]
mod storage_tests;

pub enum Backend {
    Local(Box<LocalBackend>),
    Remote(RemoteBackend),
}
impl Backend {
    pub fn open(root: &Path) -> Result<Self> {
        let state = match probe(root) {
            // A confirmed copy may have already discarded launcher enrollment.
            // Only launch, never a read-only probe, may replay the journal.
            Err(e) if e.code == ErrorCode::StartUnknown && e.detail == "identity_pending" => {
                let _guard =
                    loom_platform::StartupGuard::acquire(root, std::time::Duration::from_secs(5))?;
                loom_platform::SafeStore::recover(root)?;
                probe(root)?
            }
            result => result?,
        };
        if state.as_ref().is_some_and(|p| p.interrupted) {
            return Err(LoomError::new(
                ErrorCode::StartUnknown,
                "interrupted_instance",
            ));
        }
        // A live instance owns routing even if the desired mode has changed.
        if state.as_ref().is_some_and(|p| p.active) {
            return RemoteBackend::desktop(root, false).map(Self::Remote);
        }
        if offline_policy(root)?.0.provider.mode == ProviderMode::Local {
            let mut local = Self::Local(Box::new(LocalBackend::open(root)?));
            local.request(Action::DesktopLease)?;
            Ok(local)
        } else {
            RemoteBackend::desktop(root, true).map(Self::Remote)
        }
    }
    pub fn request(&mut self, action: Action) -> Response {
        match self {
            Self::Local(b) => b.action(action),
            Self::Remote(b) => b.request(action),
        }
    }
    pub fn gui_lease_id(&self) -> Result<String> {
        match self {
            Self::Local(b) => Ok(b.gui_lease_id().into()),
            Self::Remote(b) => b.gui_lease_id(),
        }
    }
    pub fn unsubscribe(&mut self, view_id: &str) -> Result<()> {
        match self {
            Self::Local(b) => b
                .action(Action::Unsubscribe {
                    view_id: view_id.into(),
                })
                .map(drop),
            Self::Remote(b) => b.unsubscribe(view_id),
        }
    }
    pub fn subscribe(&mut self, target: &str, control: bool) -> Result<ViewKey> {
        let view_id = format!("desktop-{target}");
        let instance_id = match self {
            Self::Local(b) => b.instance_id().to_owned(),
            Self::Remote(b) => b.instance_id()?,
        };
        match self {
            Self::Local(_) => {
                self.request(Action::Subscribe {
                    target: target.into(),
                    view_id: view_id.clone(),
                    control,
                })?;
            }
            Self::Remote(b) => b.subscribe(target, &view_id, control)?,
        }
        Ok(ViewKey {
            instance_id,
            terminal_id: target.into(),
            view_id,
        })
    }
    pub fn view<'a>(&'a mut self, key: &'a ViewKey) -> UiTerminalView<'a> {
        let surface: &mut dyn TerminalView = match self {
            Self::Local(b) => b.as_mut(),
            Self::Remote(b) => b,
        };
        UiTerminalView::new(surface, key)
    }
    pub fn step(&mut self) -> Result<bool> {
        if let Self::Local(b) = self {
            b.host().step()?;
            return Ok(!b.host().stopped());
        }
        Ok(true)
    }
}
impl Drop for Backend {
    fn drop(&mut self) {
        if let Self::Local(b) = self
            && !b.host().stopped()
        {
            b.close();
            if let Err(err) = b.host().run() {
                eprintln!("Local shutdown failed: {}", err.detail);
            }
        }
    }
}

fn malformed(field: &'static str) -> LoomError {
    LoomError::new(ErrorCode::ProtocolMismatch, field)
}

impl WorkspaceRead for Backend {
    type Metadata = Value;

    fn layout(&mut self) -> Result<(Workspace, Value)> {
        let mut reply = self.request(Action::Layout)?;
        let workspace = serde_json::from_value(reply["workspace"].take())
            .map_err(|_| malformed("workspace"))?;
        if !reply["metadata"].is_object() {
            return Err(malformed("metadata"));
        }
        Ok((workspace, reply["metadata"].take()))
    }

    fn policy(&mut self) -> Result<PolicySnapshot> {
        serde_json::from_value(self.request(Action::Policy)?).map_err(|_| malformed("policy"))
    }

    fn agents(&mut self) -> Result<(Vec<AgentStateRecord>, Option<u64>)> {
        let mut reply = self.request(Action::AgentList { target: None })?;
        let records =
            serde_json::from_value(reply["agents"].take()).map_err(|_| malformed("agents"))?;
        Ok((records, reply["now_ms"].as_u64()))
    }

    fn repositories(&mut self, layout_rev: u64) -> Result<BTreeMap<String, RepositoryGroup>> {
        let mut reply = self.request(Action::RepoStatus)?;
        if reply["layout_rev"]
            .as_u64()
            .ok_or_else(|| malformed("layout_rev"))?
            != layout_rev
        {
            // A concurrent layout edit invalidates the groups, never the desktop lease.
            return Err(LoomError::new(ErrorCode::Busy, "layout_changed"));
        }
        serde_json::from_value(reply["groups"].take()).map_err(|_| malformed("groups"))
    }
}

impl WorkspaceAdmin for Backend {
    fn create(&mut self, request: CreateTerminal) -> Result<CreatedTerminal> {
        let CreateTerminal {
            expected_layout_rev,
            argv,
            cwd,
            placement,
        } = request;
        let action = match placement {
            Placement::Tab { background } => Action::New {
                expected_layout_rev,
                argv,
                cwd,
                background,
            },
            Placement::Split { target, axis } => Action::PaneSplit {
                expected_layout_rev,
                argv,
                cwd,
                target,
                axis,
            },
        };
        serde_json::from_value(self.request(action)?).map_err(|_| malformed("created_terminal"))
    }

    fn close(&mut self, target: PaneId, terminate: bool, expected_layout_rev: u64) -> Result<()> {
        self.request(Action::PaneClose {
            target,
            terminate,
            expected_layout_rev,
        })
        .map(drop)
    }

    fn decide(&mut self, target: String, decision: ApprovalDecision) -> Result<()> {
        let mode = match decision {
            ApprovalDecision::Deny => return self.request(Action::AccessDeny { target }).map(drop),
            ApprovalDecision::Once => "once",
            ApprovalDecision::Session => "session",
        };
        self.request(Action::AccessApprove {
            target,
            mode: mode.into(),
        })
        .map(drop)
    }

    fn change_policy(&mut self, expected_rev: u64, policy: Policy) -> Result<u64> {
        self.request(Action::PolicyUpdate {
            expected_rev,
            policy,
        })?["policy_rev"]
            .as_u64()
            .ok_or_else(|| malformed("policy_rev"))
    }
}

impl Backend {
    // Only commands emitted by workspace chrome may cross this boundary.
    pub fn apply_action(&mut self, action: Action) -> Result<Option<CreatedTerminal>> {
        match action {
            Action::New {
                expected_layout_rev,
                argv,
                cwd,
                background,
            } => {
                return self
                    .create(CreateTerminal {
                        expected_layout_rev,
                        argv,
                        cwd,
                        placement: Placement::Tab { background },
                    })
                    .map(Some);
            }
            Action::PaneSplit {
                expected_layout_rev,
                argv,
                cwd,
                target,
                axis,
            } => {
                return self
                    .create(CreateTerminal {
                        expected_layout_rev,
                        argv,
                        cwd,
                        placement: Placement::Split { target, axis },
                    })
                    .map(Some);
            }
            Action::PaneClose {
                target,
                terminate,
                expected_layout_rev,
            } => self.close(target, terminate, expected_layout_rev)?,
            Action::AccessApprove { target, mode } => self.decide(
                target,
                match mode.as_str() {
                    "once" => ApprovalDecision::Once,
                    "session" => ApprovalDecision::Session,
                    _ => return Err(malformed("approval_mode")),
                },
            )?,
            Action::AccessDeny { target } => self.decide(target, ApprovalDecision::Deny)?,
            Action::PolicyUpdate {
                expected_rev,
                policy,
            } => {
                self.change_policy(expected_rev, policy)?;
            }
            Action::AccessHandback { .. }
            | Action::AccessRevoke { .. }
            | Action::SetScrollback { .. }
            | Action::TabAttach { .. }
            | Action::TabDetach { .. }
            | Action::PaneAttach { .. }
            | Action::PaneDetach { .. }
            | Action::PanelCancel { .. }
            | Action::StopWait
            | Action::StopTerminate
            | Action::StopCancel => {
                self.request(action)?;
            }
            _ => {
                return Err(LoomError::new(
                    ErrorCode::AccessDenied,
                    "unsupported_desktop_command",
                ));
            }
        }
        Ok(None)
    }
}
