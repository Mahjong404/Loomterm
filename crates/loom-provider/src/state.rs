use crate::{ids::Issued, layout};
use arc_swap::ArcSwap;
use loom_core::{Policy, ProviderMode, Workspace};
use std::sync::Arc;
mod drain;
use drain::Phase;
#[cfg(test)]
mod media_test;
mod operations;
pub(crate) mod views;

pub struct PolicyAuthSnapshot {
    pub policy: Policy,
    pub policy_rev: u64,
    pub auth_epoch: u64,
}
impl From<&loom_platform::SafeStore> for PolicyAuthSnapshot {
    fn from(store: &loom_platform::SafeStore) -> Self {
        Self {
            policy: store.policy().clone(),
            policy_rev: store.policy_rev(),
            auth_epoch: store.auth_epoch(),
        }
    }
}
use crate::terminal::Terminal;
use loom_core::{Access, ErrorCode, LoomError, Principal, Tab};
use loom_platform::{
    SafeStore,
    ipc::{Peer, ProcessIdentity},
};
use loom_protocol::{Action, Hello, RESULT_LIMIT, RESULT_SECS, Request, Response};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Completed {
    id: String,
    exit_code: Option<i32>,
    tail: String,
    ended: Instant,
}

pub struct State {
    pub store: SafeStore,
    pub connections: usize,
    views: views::Subscriptions,
    pub mode: ProviderMode,
    phase: Phase,
    ids: Issued,
    pub snapshot: Arc<ArcSwap<PolicyAuthSnapshot>>,
    unsaved: Option<Workspace>,
    storage_error: Option<LoomError>,
    attached: std::collections::BTreeSet<String>,

    hello: Hello,
    owner: ProcessIdentity,
    idle: Instant,
    live: BTreeMap<String, Terminal>,
    results: VecDeque<Completed>,
    requests: crate::ledger::Ledger,
}

impl State {
    pub fn new(store: SafeStore, hello: Hello, owner: ProcessIdentity) -> Self {
        Self {
            mode: store.policy().provider.mode,
            snapshot: Arc::new(ArcSwap::from_pointee(PolicyAuthSnapshot::from(&store))),
            ids: Issued::default(),
            unsaved: None,
            storage_error: None,
            attached: Default::default(),
            store,
            hello,
            owner,
            connections: 0,
            views: views::Subscriptions::default(),
            phase: Phase::Ready,
            idle: Instant::now(),
            live: BTreeMap::new(),
            results: VecDeque::new(),
            requests: crate::ledger::Ledger::default(),
        }
    }

    pub fn tick(&mut self) {
        let mut finished = Vec::new();
        for (id, terminal) in &mut self.live {
            if let Some(code) = terminal.poll() {
                finished.push((id.clone(), code));
            }
        }
        for (id, exit_code) in finished {
            self.requests.finish(&id);
            let terminal = self.live.remove(&id).unwrap();
            let tail = terminal.tail();
            drop(terminal);
            self.results.push_back(Completed {
                id: id.clone(),
                exit_code,
                tail,
                ended: Instant::now(),
            });
            self.attached.remove(&id);
            // Preserve templates during shutdown. A spontaneous child exit
            // only prunes panes referencing that child.
            if !matches!(self.phase, Phase::Terminate(_) | Phase::Wait(_)) {
                let mut workspace = self.workspace().clone();
                if layout::remove(&mut workspace, |p| layout::terminal(p) == id).is_ok() {
                    let _ = self.persist(workspace);
                }
            }
            self.idle = Instant::now();
        }
        while self.results.len() > RESULT_LIMIT
            || self
                .results
                .front()
                .is_some_and(|v| v.ended.elapsed() >= Duration::from_secs(RESULT_SECS))
        {
            self.results.pop_front();
        }
        self.requests.expire();
        self.advance_drain();
        self.prune_views();
    }

    pub fn principal(&self, peer: Option<&Peer>) -> Principal {
        peer.map_or(Principal::UnknownPrincipal, |p| {
            p.principal(
                Some(&self.owner),
                self.live.iter().map(|(id, t)| (id.as_str(), &t.origin)),
            )
        })
    }
    pub fn refresh(&mut self) {
        if self.store.reload_policy() == Ok(true) {
            self.snapshot
                .store(Arc::new(PolicyAuthSnapshot::from(&self.store)));
            self.prune_views();
        }
    }
    pub fn handle(&mut self, principal: Principal, request: Request) -> Response {
        self.dispatch(principal, request, false)
    }
    pub fn local(&mut self, lease: &crate::Lease, request: Request) -> Response {
        self.tick();
        self.refresh();
        if Self::is_view(&request.action) {
            return self.view_request(lease, None, &request.action);
        }
        self.dispatch(Principal::Owner, request, true)
    }
    fn dispatch(&mut self, principal: Principal, request: Request, desktop: bool) -> Response {
        self.tick();
        self.refresh();
        let access = match (&request.action, &principal) {
            (
                Action::Status
                | Action::Policy
                | Action::StopIfIdle
                | Action::StopWait
                | Action::StopTerminate
                | Action::StopCancel
                | Action::StopRetry
                | Action::StopForce,
                _,
            ) => Access::ControlPlane,
            (
                Action::Inspect { target } | Action::Read { target },
                Principal::TerminalPrincipal(id),
            ) if target == "@current" => Access::Current(id),
            _ => Access::Workspace,
        };
        if !desktop && !principal.allows(access, &self.snapshot.load().policy) {
            let reason = match principal {
                Principal::UnknownPrincipal => "unknown_principal",
                Principal::TerminalPrincipal(_) => "terminal_restricted",
                Principal::Owner => "workspace_disabled",
            };
            return Err(LoomError::new(ErrorCode::AccessDenied, reason));
        }
        if principal == Principal::Owner
            && let Some(previous) = self.requests.prepare(&request)?
        {
            return previous;
        }
        // The single admission loop covers dispatch and recording; no second request can
        // enter between process creation and publishing its receipt.
        let mut result = self.execute(&request.action, &principal);
        match &mut result {
            Ok(v) if !matches!(request.action, Action::Receipt { .. }) => {
                v["request_id"] = json!(request.request_id)
            }
            Ok(_) => {}
            Err(e) => {
                e.request_id = Some(request.request_id.clone());
                e.target = request.action.target().map(str::to_owned)
            }
        }
        if principal == Principal::Owner {
            self.requests.record(request, &result)?;
        }
        result
    }

    fn execute(&mut self, action: &Action, principal: &Principal) -> Response {
        self.admit(action)?;
        match action {
            Action::Status => Ok(self.status()),
            Action::Policy => Ok(
                json!({"policy":self.store.policy(),"policy_rev":self.store.policy_rev(),
                "auth_epoch":self.store.auth_epoch(),"policy_error":self.store.policy_error()}),
            ),
            Action::Receipt { id } => self.requests.lookup(id),
            Action::Groups => Ok(json!({"groups":self.workspace().list_groups()})),
            Action::List => Ok(
                json!({"terminals":self.live.keys().collect::<Vec<_>>(),"instance_id":self.hello.instance_id}),
            ),
            Action::StopIfIdle
            | Action::StopWait
            | Action::StopCancel
            | Action::StopTerminate
            | Action::StopRetry
            | Action::StopForce => self.stop(action),
            Action::PaneDetach { .. }
            | Action::TabDetach { .. }
            | Action::TabClose { .. }
            | Action::Split { .. }
            | Action::Layout => self.layout_action(action),
            Action::New {
                argv,
                cwd,
                background,
            } => {
                if self.store.is_faulted() {
                    return Err(LoomError::new(ErrorCode::StorageFault, "storage_read_only"));
                }
                if self.live.len() >= 128 || argv.len() > 1024 || !cwd.is_absolute() {
                    return Err(LoomError::new(ErrorCode::Busy, "launch_limits"));
                }
                let id = self.ids.next(&self.hello.instance_id);
                let mut next = self.store.workspace().clone();
                if !background {
                    next.add_tab(Tab::terminal(id.clone(), format!("pane_{id}"), id.clone()))
                        .map_err(|code| LoomError::new(code, "layout_rejected"))?;
                }
                let terminal = Terminal::spawn(argv, cwd)?;
                self.live.insert(id.clone(), terminal);
                self.ids.commit();
                let storage_err = if !background {
                    self.persist(next).err()
                } else {
                    None
                };
                let created = loom_api::CreatedTerminal {
                    terminal_id: id,
                    layout_saved: !background && storage_err.is_none(),
                    storage_err,
                };
                let mut receipt = json!({"terminal_id":created.terminal_id,"instance_id":self.hello.instance_id,"running":true,"layout_saved":created.layout_saved});
                if let Some(e) = created.storage_err {
                    receipt["storage_err"] = json!(e);
                }
                Ok(receipt)
            }
            Action::Read { .. }
            | Action::Wait { .. }
            | Action::Inspect { .. }
            | Action::Send { .. }
            | Action::Interrupt { .. }
            | Action::Attach { .. }
            | Action::Detach { .. }
            | Action::Close { .. } => self.terminal(action, principal),
            _ => Err(LoomError::new(ErrorCode::AccessDenied, "session_required")),
        }
    }

    fn terminal(&mut self, action: &Action, principal: &Principal) -> Response {
        let id = match (action.target(), principal) {
            (Some("@current"), Principal::TerminalPrincipal(id)) => id.as_str(),
            (Some(id), _) => id,
            _ => return Err(LoomError::new(ErrorCode::NotFound, "unknown_target")),
        };
        let instance = &self.hello.instance_id;
        if let Some(t) = self.live.get_mut(id) {
            match action {
                Action::Interrupt { .. } => {
                    t.send("\u{3}", false)?;
                    return Ok(json!({"interrupted":id}));
                }
                Action::Attach { .. } => {
                    self.attached.insert(id.to_owned());
                    return Ok(json!({"attached":id,"tail":t.tail()}));
                }
                Action::Detach { .. } => {
                    self.attached.remove(id);
                    return Ok(json!({"detached":id}));
                }
                Action::Send { text, enter, .. } => {
                    t.send(text, *enter)?;
                    return Ok(json!({"terminal_id":id,"accepted":true}));
                }
                Action::Close {
                    terminate: false, ..
                } => return Err(LoomError::new(ErrorCode::Busy, "active_terminal")),
                Action::Close {
                    terminate: true, ..
                } => {
                    t.stop();
                    return Ok(json!({"terminal_id":id,"stopping":true}));
                }
                _ => {}
            }
            let tail = if matches!(action, Action::Read { .. }) {
                t.tail()
            } else {
                String::new()
            };
            return Ok(json!({"terminal_id":id,"instance_id":instance,"running":true,"tail":tail}));
        }
        let missing = || LoomError::new(ErrorCode::NotFound, "unknown_target");
        if let Some(r) = self.results.iter().find(|v| v.id == id) {
            if action.mutates() {
                return Err(missing());
            }
            return Ok(
                json!({"terminal_id":id,"instance_id":instance,"running":false,"exit_code":r.exit_code,"tail":r.tail}),
            );
        }
        if let Some((previous, resource)) = id.strip_prefix("t_").and_then(|s| s.split_once('_'))
            && Uuid::parse_str(resource).is_ok()
            && Uuid::parse_str(previous).is_ok()
        {
            if previous != instance {
                return Err(LoomError::new(
                    ErrorCode::InstanceChanged,
                    "provider_identity",
                ));
            }
            if self
                .ids
                .contains(instance, id, Uuid::parse_str(resource).unwrap())
            {
                return Err(LoomError::new(ErrorCode::ResultExpired, "result_evicted"));
            }
        }
        Err(missing())
    }
}

#[cfg(test)]
impl State {
    pub(super) fn expire_wait(&mut self) {
        assert!(matches!(self.phase, Phase::Wait(_)));
        self.phase = Phase::Wait(Instant::now());
    }
}
mod control;
