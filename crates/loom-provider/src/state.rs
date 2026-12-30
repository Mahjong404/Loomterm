use crate::{ids::Issued, layout};
use arc_swap::ArcSwap;
use loom_core::{ProviderMode, Workspace};
use std::sync::Arc;
mod access;
mod admission;
mod agents;
mod drain;
mod input;
mod watch;
use drain::Phase;
#[cfg(test)]
mod media_test;
mod operations;
mod probes;
pub(crate) mod views;

mod policy;
use crate::terminal::Terminal;
use loom_core::{Access, ErrorCode, LoomError, Principal, Tab};
use loom_platform::{
    SafeStore,
    ipc::{Peer, ProcessIdentity},
};
use loom_protocol::{Action, Hello, RESULT_LIMIT, RESULT_SECS, Request, Response};
pub use policy::PolicyAuthSnapshot;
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
    tray_visible: bool,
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

    access: access::AccessState,
    parents: BTreeMap<String, String>,
    journal: watch::Journal,
    commands: BTreeMap<String, (u64, Option<u64>, u64)>,
    controls: BTreeMap<String, input::ControlLease>,
    inputs: Vec<input::Pending>,
    last_refresh: Instant,
    agents: agents::Agents,
    hello: Hello,
    owner: Option<ProcessIdentity>,
    idle: Instant,
    live: BTreeMap<String, Terminal>,
    results: VecDeque<Completed>,
    requests: crate::ledger::Ledger,
    probes: probes::Probes,
    scrollback: usize,
}

impl State {
    pub fn new(store: SafeStore, hello: Hello, owner: Option<ProcessIdentity>) -> Self {
        Self {
            tray_visible: false,
            mode: store.policy().provider.mode,
            snapshot: Arc::new(ArcSwap::from_pointee(PolicyAuthSnapshot::from(&store))),
            ids: Issued::default(),
            unsaved: None,
            storage_error: None,
            attached: Default::default(),
            store,
            access: Default::default(),
            parents: Default::default(),
            commands: Default::default(),
            journal: Default::default(),
            controls: Default::default(),
            inputs: Default::default(),
            last_refresh: Instant::now(),
            agents: Default::default(),
            hello,
            scrollback: crate::terminal::DEFAULT_HISTORY,
            owner,
            connections: 0,
            views: views::Subscriptions::default(),
            phase: Phase::Ready,
            idle: Instant::now(),
            live: BTreeMap::new(),
            results: VecDeque::new(),
            requests: crate::ledger::Ledger::default(),
            probes: Default::default(),
        }
    }

    pub fn sync_tray(&mut self, signal: &loom_platform::shutdown::Shutdown) {
        #[cfg(windows)]
        let desktop = self.views.desktop_pid();
        #[cfg(not(windows))]
        let desktop = None;
        signal.sync_tray(
            self.store.policy().service_ui.show_tray_icon,
            self.live.len(),
            desktop,
        );
        self.tray_visible = signal.tray_visible();
    }

    pub fn tick(&mut self) {
        if (self.journal.has_waiters() || !self.inputs.is_empty() || self.views.has_remote())
            && self.last_refresh.elapsed() >= Duration::from_millis(30)
            || self.mode == ProviderMode::Service
                && self.last_refresh.elapsed() >= Duration::from_secs(1)
        {
            self.refresh();
        }
        self.complete_inputs();
        self.poll_commands();
        self.poll_probes();
        self.poll_agents();
        let mut finished = Vec::new();
        for (id, terminal) in &mut self.live {
            if let Some(code) = terminal.poll() {
                finished.push((id.clone(), code));
            }
        }
        for (id, exit_code) in finished {
            self.requests.finish(&id);
            self.access.ended(&id);
            self.wake_watchers();
            let _ = self.revoke_origin(&id);
            self.publish_policy();
            self.controls.remove(&id);
            self.commands.remove(&id);
            self.journal.publish("exited", &id, None);
            self.end_agents(&id);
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
            if let Some(r) = self.results.pop_front() {
                self.parents.remove(&r.id);
            }
        }
        self.requests.expire();
        self.advance_drain();
        self.prune_views();
        self.release_expired();
        self.access.prune();
        self.wake_watchers();
    }

    pub fn principal(&self, peer: Option<&Peer>) -> Principal {
        peer.map_or(Principal::UnknownPrincipal, |p| {
            p.principal(
                self.owner.as_ref(),
                self.live.iter().map(|(id, t)| (id.as_str(), &t.origin)),
            )
        })
    }
    #[cfg(test)]
    pub fn handle(&mut self, principal: Principal, request: Request) -> Response {
        self.dispatch(principal, request, false)
    }
    pub fn local(&mut self, lease: &crate::Lease, request: Request) -> Response {
        self.tick();
        self.refresh();
        self.views.register_desktop(lease)?;
        if matches!(request.action, Action::DesktopLease) {
            return Ok(json!({"gui_lease_id":lease.id,"instance_id":self.hello.instance_id}));
        }
        if Self::is_view(&request.action) {
            return self.view_request(lease, None, &request.action);
        }
        self.dispatch(Principal::Owner, request, true)
    }
    fn dispatch(&mut self, principal: Principal, mut request: Request, desktop: bool) -> Response {
        self.tick();
        self.refresh();
        if !desktop {
            self.authorize(&principal, &request)?;
        }
        if let Some(previous) = self.requests.prepare(&principal, &request)? {
            return previous;
        }
        if let Some(expected) = request.action.layout_revision()
            && *expected != self.workspace().layout_rev
        {
            return Err(LoomError::new(ErrorCode::Conflict, "layout_revision"));
        }
        // The single admission loop covers dispatch and recording; no second request can
        // enter between process creation and publishing its receipt.
        let mut result = if request.action.target() == Some("@children") {
            self.children(&principal, &request.action)
        } else {
            self.execute(&request.action, &principal, desktop)
        };
        match &mut result {
            Ok(v) if !matches!(request.action, Action::Receipt { .. }) => {
                v["request_id"] = json!(request.request_id)
            }
            Ok(_) => {}
            Err(e) => {
                // Pending claims carry the original approval ID across polls.
                e.request_id
                    .get_or_insert_with(|| request.request_id.clone());
                e.target = request.action.target().map(str::to_owned)
            }
        }
        self.requests.record(&principal, request, &result)?;
        result
    }

    fn execute(&mut self, action: &Action, principal: &Principal, desktop: bool) -> Response {
        self.admit(action)?;
        match action {
            Action::Status => Ok(self.status()),
            Action::PolicyUpdate {
                expected_rev,
                policy,
            } => {
                self.store.save_policy(*expected_rev, policy)?;
                if self.store.policy_rev() != *expected_rev {
                    self.policy_changed();
                }
                Ok(json!({"policy_rev":self.store.policy_rev(),"auth_epoch":self.auth_epoch()}))
            }
            Action::SetScrollback { lines } => {
                if u64::from(*lines) > crate::terminal::MAX_HISTORY as u64 {
                    return Err(LoomError::new(
                        ErrorCode::Conflict,
                        "scrollback_out_of_range",
                    ));
                }
                self.scrollback = *lines as usize;
                for terminal in self.live.values() {
                    let config = loomterm_runtime::term::RuntimeConfig {
                        scrollback: self.scrollback,
                        ..Default::default()
                    };
                    let _ = terminal.pty.update_config(config);
                }
                Ok(json!({"scrollback": self.scrollback}))
            }
            Action::Policy => Ok(
                json!({"policy":self.store.policy(),"policy_rev":self.store.policy_rev(),
                "auth_epoch":self.auth_epoch(),"cli_enabled":self.cli_enabled(),"policy_error":self.store.policy_error()}),
            ),
            Action::Receipt { id } => self.requests.lookup(principal, id),
            Action::AccessStatus
            | Action::AccessRevoke { .. }
            | Action::AccessDeny { .. }
            | Action::ApprovalSimulator { .. }
            | Action::ApprovalClaim { .. }
            | Action::AccessApprove { .. } => {
                let r = self.access_action(action, principal);
                if r.is_ok() && !matches!(action, Action::AccessStatus) {
                    self.journal.publish("access", "", None);
                }
                self.publish_policy();
                self.wake_watchers();
                r
            }
            Action::AgentEmit { .. } | Action::AgentList { .. } | Action::AgentMarkRead { .. } => {
                self.agent_action(action, principal)
            }
            Action::ListPage {
                state,
                limit,
                cursor,
            } => self.list_page(state.as_deref(), *limit, cursor.as_deref()),
            Action::Watch { target, cursor, .. } => {
                let fixed = target
                    .as_deref()
                    .map(|t| self.resolve(principal, t))
                    .transpose()?;
                self.watch(principal, fixed.as_deref(), cursor.as_deref(), desktop)
            }
            Action::GroupCreate { .. }
            | Action::GroupAssign { .. }
            | Action::GroupDelete { .. } => self.layout_action(action),
            Action::Groups => Ok(json!({"groups":self.workspace().list_groups()})),
            Action::List => self.list_page(None, 128, None),
            Action::StopIfIdle
            | Action::StopWait
            | Action::StopCancel
            | Action::StopTerminate
            | Action::StopRetry
            | Action::StopForce => self.stop(action),
            Action::RepoStatus
            | Action::FilesList { .. }
            | Action::GitStatus { .. }
            | Action::PanelCancel { .. } => self.probe_action(action),
            Action::PaneAttach { .. }
            | Action::TabAttach { .. }
            | Action::PaneClose { .. }
            | Action::PaneDetach { .. }
            | Action::TabDetach { .. }
            | Action::TabClose { .. }
            | Action::Split { .. }
            | Action::Layout => self.layout_action(action),
            Action::New { argv, cwd, .. } | Action::PaneSplit { argv, cwd, .. } => {
                let background = matches!(
                    action,
                    Action::New {
                        background: true,
                        ..
                    }
                );
                if self.live.len() >= 128 || argv.len() > 1024 || !cwd.is_absolute() {
                    return Err(LoomError::new(ErrorCode::Busy, "launch_limits"));
                }
                let id = self.ids.next(&self.hello.instance_id);
                let mut next = self.workspace().clone();
                if let Action::PaneSplit { target, axis, .. } = action {
                    layout::insert(&mut next, target, *axis, &id)?;
                } else if !background {
                    next.add_tab(Tab::terminal(id.clone(), format!("pane_{id}"), id.clone()))
                        .map_err(|code| LoomError::new(code, "layout_rejected"))?;
                }
                let terminal = Terminal::launch(
                    argv,
                    cwd,
                    &self.store.identity().last_known_path,
                    self.scrollback,
                )?;
                self.live.insert(id.clone(), terminal);
                if let Principal::TerminalPrincipal(parent) = principal {
                    self.parents.insert(id.clone(), parent.clone());
                }
                self.journal.publish("created", &id, None);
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
            Action::AccessHandback { .. }
            | Action::Run { .. }
            | Action::ReadResult { .. }
            | Action::ResultWait { .. }
            | Action::Kill { .. }
            | Action::TerminalKey { .. }
            | Action::Read { .. }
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
        let fixed = self.resolve(principal, action.target().ok_or_else(layout::missing)?)?;
        let id = fixed.as_str();
        if self.live.contains_key(id) {
            match action {
                Action::Attach { .. } => {
                    self.takeover(id, None)?;
                    self.attached.insert(id.to_owned());
                    return Ok(json!({"attached":id,"tail":self.live[id].tail()}));
                }
                Action::Detach { .. } | Action::AccessHandback { .. } => {
                    self.release_control(id, matches!(action, Action::AccessHandback { .. }))?;
                    self.attached.remove(id);
                    return Ok(
                        json!({"detached":id,"human_override_locked":self.controls[id].human_override_locked}),
                    );
                }
                Action::Interrupt { .. }
                | Action::Send { .. }
                | Action::TerminalKey { .. }
                | Action::Run { .. } => {
                    let (pending, value) = self.submit(id, principal, action)?;
                    return input::settle(pending, value);
                }
                Action::ResultWait { command_id, .. } | Action::ReadResult { command_id, .. } => {
                    return self.command_result(
                        id,
                        command_id,
                        matches!(action, Action::ReadResult { .. }),
                    );
                }
                Action::Close {
                    terminate: false, ..
                } => return Err(LoomError::new(ErrorCode::Busy, "active_terminal")),
                Action::Kill { .. }
                | Action::Close {
                    terminate: true, ..
                } => {
                    self.live.get_mut(id).unwrap().stop();
                    return Ok(json!({"terminal_id":id,"stopping":true}));
                }
                _ => {}
            }
            let tail = if matches!(action, Action::Read { .. }) {
                self.live[id].tail()
            } else {
                String::new()
            };
            let mut info = self.metadata(id);
            info["instance_id"] = json!(self.hello.instance_id);
            info["tail"] = json!(tail);
            info["cursor"] = json!(self.cursor());
            if *principal == Principal::Owner && matches!(action, Action::Inspect { .. }) {
                info["workspace"] = json!(self.workspace());
            }
            return Ok(info);
        }
        let instance = &self.hello.instance_id;
        let missing = || LoomError::new(ErrorCode::NotFound, "unknown_target");
        if let Some(r) = self.results.iter().find(|v| v.id == id) {
            if matches!(
                action,
                Action::ReadResult { .. } | Action::ResultWait { .. }
            ) {
                return Err(LoomError::new(ErrorCode::ResultExpired, "command_evicted"));
            }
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
