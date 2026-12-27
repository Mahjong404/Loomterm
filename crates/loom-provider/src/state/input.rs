//! Remote submissions remain pending so a blocked PTY cannot monopolize admission.
use super::*;
use crate::transport::{Lease, Reply};
use loom_protocol::Result;
use loomterm_runtime::term::pty::{
    CommitCheck, CommitDenial, InputOutcome, PendingInput, RunPermit,
};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct ControlLease {
    holder: Option<Principal>,
    control_epoch: Arc<AtomicU64>,
    pub human_override_locked: bool,
    // Handback remains effective across tab changes and Desktop reattachment.
    handed_back: bool,
    expires_at: Option<Instant>,
    connection: Option<Lease>,
}

impl ControlLease {
    pub fn occupied(&self) -> bool {
        self.holder.is_some()
    }
    pub(super) fn held_by_desktop(&self, state: &State) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|l| l.live() && state.views.is_desktop(l))
    }
    pub fn status(&self) -> Value {
        json!({"holder":match self.holder.as_ref() {
            Some(Principal::Owner)=> Some("owner"),
            Some(Principal::TerminalPrincipal(id))=>Some(id.as_str()),
            _=>None,
        }, "control_epoch":self.control_epoch.load(Ordering::Acquire),
        "human_override_locked":self.human_override_locked, "handed_back":self.handed_back,
        "remaining_ms":self.expires_at.map(|t|t.saturating_duration_since(Instant::now()).as_millis())})
    }
    fn invalidate(&mut self) {
        self.control_epoch.fetch_add(1, Ordering::AcqRel);
        self.holder = None;
        self.connection = None;
        self.expires_at = None;
    }
}

pub(super) struct Pending {
    receipt: PendingInput,
    value: Value,
    deadline: Instant,
    principal: Principal,
    req: Request,
    reply: Reply,
}

pub(super) fn queue_error(e: std::io::Error) -> LoomError {
    use std::io::ErrorKind::*;
    match e.kind() {
        WouldBlock => LoomError::new(ErrorCode::Busy, "input_queue_full"),
        InvalidInput | InvalidData => LoomError::new(ErrorCode::Conflict, "invalid_input"),
        BrokenPipe => LoomError::new(ErrorCode::ProviderStopping, "terminal_stopping"),
        _ => unknown(),
    }
}
fn unknown() -> LoomError {
    LoomError::new(ErrorCode::DeliveryUnknown, "input_unconfirmed")
}
fn outcome(result: InputOutcome, mut value: Value) -> Response {
    match result {
        InputOutcome::Committed { bytes } => {
            value["committed_bytes"] = json!(bytes);
            Ok(value)
        }
        InputOutcome::Denied { reason, bytes: 0 } => Err(match reason {
            CommitDenial::AccessDenied => access::denied("permission_revoked"),
            CommitDenial::ControlRevoked => LoomError::new(ErrorCode::ControlRevoked, "lease_lost"),
            CommitDenial::Busy => busy(),
        }),
        _ => Err(unknown()),
    }
}
fn busy() -> LoomError {
    LoomError::new(ErrorCode::Busy, "shell_not_idle")
}
pub(super) fn settle(input: PendingInput, value: Value) -> Response {
    outcome(input.wait(Duration::from_millis(60)), value)
}

impl State {
    pub(super) fn disable_cli(&mut self) {
        self.access.clear_cli();
        for (id, c) in &mut self.controls {
            if c.connection
                .as_ref()
                .is_some_and(|l| self.views.is_desktop(l))
            {
                continue;
            }
            c.invalidate();
            if let Some(t) = self.live.get(id) {
                let _ = t.pty.input_barrier();
            }
        }
    }

    pub(super) fn takeover(&mut self, id: &str, lease: Option<Lease>) -> Result<()> {
        self.invalidate_control(id)?;
        let c = self.controls.get_mut(id).unwrap();
        c.holder = Some(Principal::Owner);
        c.connection = lease;
        c.human_override_locked = true;
        c.handed_back = false;
        self.journal.publish("takeover", id, None);
        Ok(())
    }

    fn invalidate_control(&mut self, id: &str) -> Result<()> {
        let t = self.live.get(id).ok_or_else(layout::missing)?;
        let c = self.controls.entry(id.into()).or_default();
        c.invalidate();
        self.views.release(id);
        let receipt = t.pty.input_barrier().map_err(queue_error)?;
        settle(receipt, json!({})).map(drop)
    }

    pub(super) fn release_control(&mut self, id: &str, handback: bool) -> Result<()> {
        self.invalidate_control(id)?;
        self.journal.publish("control", id, None);
        if handback {
            let c = self.controls.get_mut(id).unwrap();
            c.human_override_locked = false;
            c.handed_back = true;
        }
        Ok(())
    }

    pub(super) fn release_expired(&mut self) {
        for c in self.controls.values_mut() {
            if c.connection.as_ref().is_some_and(|l| !l.live())
                || c.expires_at.is_some_and(|t| t <= Instant::now())
            {
                c.invalidate();
            }
        }
    }

    pub(super) fn revoke_origin(&mut self, origin: &str) -> Result<()> {
        let principal = Principal::TerminalPrincipal(origin.into());
        let ids = self
            .controls
            .iter()
            .filter(|(_, c)| c.holder.as_ref() == Some(&principal))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        // Fence every affected terminal before waiting. A stalled writer
        // cannot multiply the revocation budget by the number of terminals.
        let deadline = Instant::now() + Duration::from_millis(60);
        let mut barriers = Vec::with_capacity(ids.len());
        for id in ids {
            self.controls.get_mut(&id).unwrap().invalidate();
            self.views.release(&id);
            barriers.push(self.live[&id].pty.input_barrier().map_err(queue_error));
        }
        for receipt in barriers {
            outcome(
                receipt?.wait(deadline.saturating_duration_since(Instant::now())),
                Value::Null,
            )?;
        }
        Ok(())
    }

    pub(super) fn check_input(
        &mut self,
        id: &str,
        p: &Principal,
        run: Option<RunPermit>,
        resize: bool,
    ) -> Result<CommitCheck> {
        let terminal = self.live.get(id).ok_or_else(layout::missing)?;
        let c = self.controls.entry(id.into()).or_default();
        let grant = self.access.grant(p);
        if *p != Principal::Owner && (grant.is_none() || c.human_override_locked) {
            return Err(access::denied("human_control"));
        }
        if c.holder.as_ref().is_some_and(|holder| holder != p) {
            return Err(LoomError::new(ErrorCode::ControlRevoked, "control_held"));
        }
        c.holder = Some(p.clone());
        if c.connection.is_none() {
            c.expires_at = Some(Instant::now() + Duration::from_secs(2));
        }
        let expires = c.expires_at;
        let epoch = c.control_epoch.clone();
        let expected = epoch.load(Ordering::Acquire);
        let lease = c.connection.clone();
        let policy = self.snapshot.clone();
        let shell = terminal.pty.shell_commands();
        let first = AtomicBool::new(true);
        Ok(Arc::new(move || {
            if grant.as_ref().is_some_and(|g| !g.live())
                || !policy.load().policy.access.cli_workspace_api && lease.is_none()
            {
                return Err(CommitDenial::AccessDenied);
            }
            if epoch.load(Ordering::Acquire) != expected
                || lease.as_ref().is_some_and(|l| !l.live())
                || expires.is_some_and(|t| Instant::now() >= t)
            {
                return Err(CommitDenial::ControlRevoked);
            }
            if !resize && first.swap(false, Ordering::AcqRel) {
                if let Some(permit) = run {
                    if !shell.commit_run(permit) {
                        return Err(CommitDenial::Busy);
                    }
                } else {
                    shell.commit_user_input();
                }
            }
            Ok(())
        }))
    }

    pub(super) fn submit(
        &mut self,
        id: &str,
        p: &Principal,
        a: &Action,
    ) -> Result<(PendingInput, Value)> {
        let mut value =
            json!({"instance_id":self.hello.instance_id,"terminal_id":id,"accepted":true});
        let mut run = None;
        let bytes = match a {
            Action::Send { text, enter, .. } => {
                let mut bytes = text.as_bytes().to_vec();
                if *enter {
                    bytes.push(b'\r');
                }
                bytes
            }
            Action::Run { command, .. } => {
                if command.trim().is_empty() || command.chars().any(char::is_control) {
                    return Err(busy());
                }
                let shell = self
                    .live
                    .get(id)
                    .ok_or_else(layout::missing)?
                    .pty
                    .shell_commands();
                let permit = shell.arm_run().ok_or_else(busy)?;
                value["command_id"] = json!(format!("r_{}", permit.command_id()));
                value["running"] = json!(true);
                run = Some(permit);
                format!("{command}\r").into_bytes()
            }
            Action::Interrupt { .. } => {
                value["interrupted"] = json!(id);
                vec![3]
            }
            Action::TerminalKey { .. } => Vec::new(),
            _ => return Err(access::denied("unsupported_input")),
        };
        if bytes.len() > 65536 {
            return Err(LoomError::new(ErrorCode::Busy, "input_too_large"));
        }
        let check = self.check_input(id, p, run, false)?;
        let pty = &self.live[id].pty;
        let pending = if let Action::TerminalKey { key, modifiers, .. } = a {
            pty.submit_key(key, *modifiers, check)
        } else {
            pty.submit_input(bytes, check)
        }
        .map_err(queue_error)?;
        Ok((pending, value))
    }

    pub(super) fn is_input(&self, a: &Action) -> bool {
        matches!(
            a,
            Action::Send { .. }
                | Action::Interrupt { .. }
                | Action::Run { .. }
                | Action::TerminalKey { .. }
        ) && a.target() != Some("@children")
    }

    pub(super) fn remote_input(&mut self, p: Principal, req: Request, reply: Reply) {
        let mut pair = None;
        let result = (|| {
            self.refresh();
            self.authorize(&p, &req)?;
            self.admit(&req.action)?;
            if let Some(result) = self.requests.prepare(&p, &req)? {
                return result;
            }
            let id = self.resolve(&p, req.action.target().unwrap())?;
            let pending = match self.submit(&id, &p, &req.action) {
                Ok(v) => v,
                Err(mut e) => {
                    e.request_id = Some(req.request_id.clone());
                    e.target = Some(id);
                    let result = Err(e);
                    self.requests.record(&p, req.clone(), &result)?;
                    return result;
                }
            };
            // Reserve the key before yielding. Concurrent duplicates can only
            // see the unknown receipt, never a second submission.
            self.requests.record(&p, req.clone(), &Err(unknown()))?;
            pair = Some(pending);
            Ok(Value::Null)
        })();
        if let Some((receipt, value)) = pair {
            self.inputs.push(Pending {
                receipt,
                value,
                deadline: Instant::now() + Duration::from_secs(2),
                principal: p,
                req,
                reply,
            });
        } else {
            reply.finish(result)
        }
    }

    pub(super) fn complete_inputs(&mut self) {
        let mut i = 0;
        while i < self.inputs.len() {
            let item = &self.inputs[i];
            let result = item.receipt.try_outcome();
            if result.is_none() && Instant::now() < item.deadline {
                i += 1;
                continue;
            }
            let item = self.inputs.swap_remove(i);
            let mut reply = outcome(
                result.unwrap_or(InputOutcome::DeliveryUnknown { bytes: 0 }),
                item.value,
            );
            match &mut reply {
                Ok(v) => v["request_id"] = json!(item.req.request_id),
                Err(e) => {
                    e.request_id = Some(item.req.request_id.clone());
                    e.target = item.req.action.target().map(str::to_owned);
                }
            }
            let _ = self.requests.record(&item.principal, item.req, &reply);
            item.reply.finish(reply);
        }
    }

    pub(super) fn command_scope(&self, id: &str, active: bool) -> Option<String> {
        let s = self.live.get(id)?.pty.shell_commands().snapshot();
        s.active
            .or_else(|| {
                if active {
                    None
                } else {
                    s.last_completed.map(|v| v.command_id)
                }
            })
            .map(|n| format!("r_{n}"))
    }

    pub(super) fn command_output(&self, id: &str, command: &str) -> Result<String> {
        command
            .strip_prefix("r_")
            .and_then(|v| v.parse().ok())
            .and_then(|n| self.live.get(id)?.pty.shell_commands().output(n))
            .ok_or_else(|| LoomError::new(ErrorCode::ResultExpired, "command_output_unavailable"))
    }

    pub(super) fn command_result(&self, id: &str, command: &str, read: bool) -> Response {
        let s = self.live[id].pty.shell_commands().snapshot();
        let n = command
            .strip_prefix("r_")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(layout::missing)?;
        let done = s.last_completed.filter(|c| c.command_id == n);
        if done.is_none() && n <= s.latest && s.active != Some(n) {
            return Err(LoomError::new(ErrorCode::ResultExpired, "command_evicted"));
        }
        let mut value = json!({"terminal_id":id,"command_id":command,"running":done.is_none(),"exit_code":done.and_then(|c|c.exit_code)});
        if read {
            value["output"] = json!(self.command_output(id, command)?);
        }
        Ok(value)
    }
}
