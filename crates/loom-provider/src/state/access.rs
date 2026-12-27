use super::*;
use loom_protocol::{ApprovalScope, Result};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_APPROVALS: usize = 128;
const APPROVAL_LIFETIME: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(super) struct Grant(Arc<AtomicBool>);

impl Grant {
    fn new() -> Self {
        Self(Arc::new(AtomicBool::new(true)))
    }
    pub fn live(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn revoke(&self) {
        self.0.store(false, Ordering::Release);
    }
}

enum Decision {
    Pending,
    Snapshot {
        command_id: String,
        frozen_lines: String,
    },
    Stream {
        command_id: String,
    },
    Trust,
}

struct Approval {
    origin: String,
    instance: String,
    target: String,
    scope: ApprovalScope,
    request_id: String,
    digest: [u8; 32],
    command_id: Option<String>,
    expires: Instant,
    decision: Decision,
}

struct Trust {
    origin: String,
    grant: Grant,
}

#[derive(Default)]
pub(super) struct AccessState {
    simulator: bool,
    requests: BTreeMap<String, Approval>,
    trusted: BTreeMap<String, Trust>,
    epoch: u64,
}

pub(super) fn denied(detail: &'static str) -> LoomError {
    LoomError::new(ErrorCode::AccessDenied, detail)
}

fn approval_error(detail: &'static str, approval_id: &str) -> LoomError {
    let mut error = denied(detail);
    error.request_id = Some(approval_id.to_owned());
    error
}

impl AccessState {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn grant(&self, principal: &Principal) -> Option<Grant> {
        let Principal::TerminalPrincipal(origin) = principal else {
            return None;
        };
        self.trusted
            .values()
            .find(|t| &t.origin == origin)
            .map(|t| t.grant.clone())
    }

    fn revoke(&mut self, id: &str) -> Result<Option<String>> {
        if let Some(trust) = self.trusted.remove(id) {
            trust.grant.revoke();
            self.epoch += 1;
            let origin = trust.origin;
            self.requests.retain(|_, a| a.origin != origin);
            return Ok(Some(origin));
        }
        if self.requests.remove(id).is_some() {
            self.epoch += 1;
            return Ok(None);
        }
        Err(denied("approval_unavailable"))
    }

    pub fn ended(&mut self, terminal: &str) {
        self.requests
            .retain(|_, a| a.origin != terminal && a.target != terminal);
        self.trusted.retain(|_, t| {
            if t.origin == terminal {
                t.grant.revoke();
                self.epoch += 1;
                false
            } else {
                true
            }
        });
    }

    pub fn desktop_lost(&mut self) {
        self.requests.clear();
    }

    pub fn clear_cli(&mut self) {
        self.requests.clear();
        for trust in self.trusted.values() {
            trust.grant.revoke();
        }
        self.trusted.clear();
    }

    pub fn prune(&mut self) {
        let now = Instant::now();
        self.requests.retain(|_, a| a.expires > now);
    }
}

impl State {
    pub(super) fn require_approval(
        &mut self,
        origin: &str,
        target: &str,
        scope: ApprovalScope,
        request: &Request,
    ) -> LoomError {
        let request_id = request.request_id.as_str();
        let Ok(digest) = crate::ledger::digest(request) else {
            return denied("invalid_request");
        };
        if !self.access.simulator && !self.views.has_live_desktop_lease() {
            return denied("approval_required_no_gui");
        }
        if let Some((id, request)) = self
            .access
            .requests
            .iter()
            .find(|(_, a)| a.origin == origin && a.request_id == request_id)
        {
            if request.digest != digest || request.target != target || request.scope != scope {
                return LoomError::new(ErrorCode::Conflict, "request_reused");
            }
            return approval_error("approval_required", id);
        }
        if !self.live.contains_key(target) {
            return denied("target_unavailable");
        }
        if self.access.requests.len() >= MAX_APPROVALS {
            return LoomError::new(ErrorCode::Busy, "approval_capacity");
        }
        let command_id = self.command_scope(target, scope == ApprovalScope::CommandStream);
        let id = format!("a_{}", Uuid::now_v7());
        self.access.requests.insert(
            id.clone(),
            Approval {
                origin: origin.into(),
                target: target.into(),
                scope,
                instance: self.hello.instance_id.clone(),
                request_id: request_id.into(),
                digest,
                command_id,
                expires: Instant::now() + APPROVAL_LIFETIME,
                decision: Decision::Pending,
            },
        );
        self.journal.publish("approval", target, None);
        approval_error("approval_required", &id)
    }

    pub(super) fn access_action(&mut self, action: &Action, principal: &Principal) -> Response {
        match action {
            Action::AccessStatus => {
                let approvals = self.access.requests.iter().map(|(id, a)| {
                    let decision = match a.decision {
                        Decision::Pending => "pending",
                        Decision::Snapshot { .. } | Decision::Stream { .. } => "once",
                        Decision::Trust => "session",
                    };
                    json!({"approval_id":id,"business_request_id":a.request_id,
                        "origin_terminal_id":a.origin,"instance_id":a.instance,"terminal_id":a.target,
                        "scope":a.scope,"command_id":a.command_id,"decision":decision,
                        "remaining_ms":a.expires.saturating_duration_since(Instant::now()).as_millis()})
                }).collect::<Vec<_>>();
                let trusts = self
                    .access
                    .trusted
                    .iter()
                    .map(|(id, t)| json!({"id":id,"origin_terminal_id":t.origin}))
                    .collect::<Vec<_>>();
                Ok(json!({"approvals":approvals,"trusts":trusts,
                    "auth_epoch":self.auth_epoch(),"simulator":self.access.simulator}))
            }
            Action::ApprovalSimulator { enabled } => {
                self.access.simulator = *enabled;
                if !enabled {
                    self.access.requests.clear();
                    self.access.epoch += 1;
                }
                Ok(json!({"enabled":enabled}))
            }
            Action::AccessRevoke { target } if target == "@all" => {
                let origins: Vec<_> = self
                    .access
                    .trusted
                    .values()
                    .map(|t| t.origin.clone())
                    .collect();
                self.access.clear_cli();
                if !origins.is_empty() {
                    self.access.epoch += 1;
                }
                let mut first = None;
                for origin in &origins {
                    if let Err(e) = self.revoke_origin(origin) {
                        first.get_or_insert(e);
                    }
                }
                if let Some(e) = first {
                    return Err(e);
                }
                Ok(json!({"revoked":origins.len(),"auth_epoch":self.auth_epoch()}))
            }
            Action::AccessRevoke { target } => {
                let origin = self.access.revoke(target)?;
                self.wake_watchers();
                if let Some(origin) = origin {
                    self.revoke_origin(&origin)?;
                }
                Ok(json!({"revoked":target,"auth_epoch":self.auth_epoch()}))
            }
            Action::AccessDeny { target } => {
                if !self
                    .access
                    .requests
                    .get(target)
                    .is_some_and(|a| matches!(a.decision, Decision::Pending))
                {
                    return Err(denied("approval_unavailable"));
                }
                self.access.requests.remove(target);
                Ok(json!({"denied":target}))
            }
            Action::AccessApprove { target, mode } => self.approve(target, mode),
            Action::ApprovalClaim { target } => self.claim(principal, target),
            _ => Err(denied("access_action")),
        }
    }

    fn approve(&mut self, id: &str, mode: &str) -> Response {
        let approval = self
            .access
            .requests
            .get(id)
            .ok_or_else(|| denied("approval_unavailable"))?;
        if !matches!(approval.decision, Decision::Pending) {
            return Err(LoomError::new(ErrorCode::Conflict, "approval_resolved"));
        }
        let decision = match (mode, approval.scope) {
            ("once", ApprovalScope::OutputSnapshot) => {
                let command_id = approval
                    .command_id
                    .clone()
                    .ok_or_else(|| denied("command_unconfirmed"))?;
                let frozen_lines = self.command_output(&approval.target, &command_id)?;
                Decision::Snapshot {
                    command_id,
                    frozen_lines,
                }
            }
            ("once", ApprovalScope::CommandStream) => {
                let command_id = approval
                    .command_id
                    .clone()
                    .ok_or_else(|| denied("command_unconfirmed"))?;
                if self.command_scope(&approval.target, true).as_deref() != Some(&command_id) {
                    return Err(denied("command_ended"));
                }
                Decision::Stream { command_id }
            }
            ("session", _) => {
                if self
                    .access
                    .grant(&Principal::TerminalPrincipal(approval.origin.clone()))
                    .is_some()
                {
                    return Err(LoomError::new(
                        ErrorCode::Conflict,
                        "session_already_trusted",
                    ));
                }
                self.access.trusted.insert(
                    id.into(),
                    Trust {
                        origin: approval.origin.clone(),
                        grant: Grant::new(),
                    },
                );
                self.access.epoch += 1;
                Decision::Trust
            }
            _ => return Err(denied("approval_scope")),
        };
        self.access
            .requests
            .get_mut(id)
            .expect("approval exists")
            .decision = decision;
        Ok(json!({"approved":id,"mode":mode,"auth_epoch":self.auth_epoch()}))
    }

    fn claim(&mut self, principal: &Principal, id: &str) -> Response {
        let a = self.access.requests.get(id).filter(|a| {
            matches!(principal, Principal::TerminalPrincipal(origin) if *origin == a.origin)
        }).ok_or_else(|| denied("approval_unavailable"))?;
        let result = match &a.decision {
            Decision::Pending => return Err(approval_error("approval_pending", id)),
            Decision::Snapshot {
                command_id,
                frozen_lines,
            } => json!({
                "terminal_id":a.target,"command_id":command_id,"frozen_lines":frozen_lines,"max_reads":1}),
            Decision::Stream { command_id } => {
                if self.command_scope(&a.target, true).as_deref() != Some(command_id) {
                    return Err(denied("command_ended"));
                }
                return Ok(json!({"stream":id,"terminal_id":a.target,"command_id":command_id}));
            }
            Decision::Trust => json!({"trust_id":id,"scope":"workspace"}),
        };
        self.access.requests.remove(id);
        Ok(result)
    }

    pub(super) fn stream_scope(&self, principal: &Principal, id: &str) -> Result<(String, String)> {
        let a = self.access.requests.get(id).filter(|a| {
            matches!(principal, Principal::TerminalPrincipal(origin) if *origin == a.origin)
        }).ok_or_else(|| denied("approval_unavailable"))?;
        if let Decision::Stream { command_id } = &a.decision
            && self.command_scope(&a.target, true).as_deref() == Some(command_id)
        {
            return Ok((a.target.clone(), command_id.clone()));
        }
        Err(denied("command_ended"))
    }

    pub(super) fn publish_policy(&self) {
        let mut snapshot = PolicyAuthSnapshot::from(&self.store);
        snapshot.auth_epoch = self.auth_epoch();
        self.snapshot.store(Arc::new(snapshot));
    }
    pub(super) fn auth_epoch(&self) -> u64 {
        self.store.auth_epoch() + self.access.epoch()
    }
}
