use super::*;
use access::denied;
use loom_protocol::{ApprovalScope, Result};

impl State {
    pub(super) fn resolve(&self, principal: &Principal, target: &str) -> Result<String> {
        let source = || match principal {
            Principal::TerminalPrincipal(id) => Ok(id),
            _ => Err(denied("origin_unavailable")),
        };
        match target {
            "@current" => Ok(source()?.clone()),
            "@focused" => self.focused_terminal().ok_or_else(layout::missing),
            "@parent" => self
                .parents
                .get(source()?)
                .cloned()
                .ok_or_else(layout::missing),
            "@children" => Err(LoomError::new(ErrorCode::Ambiguous, "multiple_targets")),
            id if id.starts_with('@') => Err(layout::missing()),
            id => Ok(id.into()),
        }
    }

    pub(super) fn authorize(&mut self, p: &Principal, r: &Request) -> Result<()> {
        use Action::*;
        let policy = self.store.policy();
        if matches!(
            r.action,
            Status
                | Policy
                | PolicyUpdate { .. }
                | SetScrollback { .. }
                | StopIfIdle
                | StopWait
                | StopTerminate
                | StopCancel
                | StopRetry
                | StopForce
                | AccessStatus
                | AccessRevoke { .. }
                | AccessHandback { .. }
                | AccessApprove { .. }
                | AccessDeny { .. }
                | ApprovalSimulator { .. }
                | FocusReport { .. }
        ) {
            return if p.allows(Access::ControlPlane, policy) {
                Ok(())
            } else {
                Err(denied(if *p == Principal::UnknownPrincipal {
                    "unknown_principal"
                } else {
                    "terminal_restricted"
                }))
            };
        }
        if !self.cli_enabled() {
            return Err(denied("workspace_disabled"));
        }
        let origin = match p {
            Principal::Owner => return Ok(()),
            Principal::UnknownPrincipal => return Err(denied("unknown_principal")),
            Principal::TerminalPrincipal(origin) if self.live.contains_key(origin) => origin,
            _ => return Err(denied("origin_ended")),
        };
        match &r.action {
            Inspect { target }
            | Read { target }
            | AgentEmit { target, .. }
            | AgentList {
                target: Some(target),
            } if target == "@current" => return Ok(()),
            ApprovalClaim { .. } => return Ok(()),
            Watch {
                target: Some(id), ..
            } if id.starts_with("a_") => return Ok(()),
            Action::ApprovalRequest { target, scope } => {
                let fixed = self.resolve(p, target)?;
                return Err(self.require_approval(origin, &fixed, *scope, r));
            }
            // Trust never delegates destructive control or the ability to
            // report a different agent's state.
            Kill { .. }
            | Close {
                terminate: true, ..
            }
            | PaneClose { .. }
            | PaneSplit { .. }
            | PaneAttach { .. }
            | TabAttach { .. }
            | FilesList { .. }
            | GitStatus { .. }
            | RepoStatus
            | PanelCancel { .. }
            | TabClose { .. }
            | AgentEmit { .. }
            | AgentMarkRead { .. }
            | Attach { .. }
            | Detach { .. } => return Err(denied("terminal_restricted")),
            _ => {}
        }
        if self.access.grant(p).is_some() {
            return Ok(());
        }
        let scope = match &r.action {
            Read { .. } => ApprovalScope::OutputSnapshot,
            Watch {
                target: Some(_), ..
            } => ApprovalScope::CommandStream,
            Send { .. } | Interrupt { .. } | TerminalKey { .. } => ApprovalScope::Send,
            Run { .. } => ApprovalScope::Run,
            _ => return Err(denied("terminal_restricted")),
        };
        let target = self.resolve(p, r.action.target().ok_or_else(layout::missing)?)?;
        Err(self.require_approval(origin, &target, scope, r))
    }

    pub(super) fn children(&mut self, principal: &Principal, action: &Action) -> Response {
        let origin = self.resolve(principal, "@current")?;
        let ids: Vec<_> = self
            .parents
            .iter()
            .filter(|(_, parent)| **parent == origin)
            .map(|(id, _)| id.clone())
            .collect();
        let mut items = Vec::new();
        for id in ids {
            let mut child = action.clone();
            use Action::*;
            match &mut child {
                Read { target }
                | Inspect { target }
                | Send { target, .. }
                | Run { target, .. }
                | TerminalKey { target, .. }
                | Interrupt { target }
                | Close { target, .. }
                | Kill { target } => *target = id.clone(),
                _ => return Err(LoomError::new(ErrorCode::Ambiguous, "invalid_batch")),
            }
            let result = self.execute(&child, principal, false);
            items.push(match result {
                Ok(value) => json!({"target":id,"result":value}),
                Err(e) => json!({"target":id,"error":e}),
            });
        }
        Ok(json!({"items":items}))
    }
}
