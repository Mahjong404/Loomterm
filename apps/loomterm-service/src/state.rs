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
    pub draining: bool,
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
            store,
            hello,
            owner,
            connections: 0,
            draining: false,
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
            let mut workspace = self.store.workspace().clone();
            if workspace.remove_tab(&id).is_ok() {
                let _ = self.store.save_workspace(&workspace);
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
        if self.connections == 0
            && self.live.is_empty()
            && self.idle.elapsed().as_secs() >= self.store.policy().provider.idle_exit_secs
        {
            self.draining = true;
        }
    }

    pub fn handle(&mut self, peer: Option<&Peer>, request: Request) -> Response {
        if self.draining {
            return Err(LoomError::new(ErrorCode::ProviderStopping, "draining"));
        }
        self.tick();
        let principal = peer.map_or(Principal::UnknownPrincipal, |p| {
            p.principal(
                Some(&self.owner),
                self.live.iter().map(|(id, t)| (id.as_str(), &t.origin)),
            )
        });
        let _ = self.store.reload_policy(); // An invalid external draft retains the last valid snapshot.
        let access = match (&request.action, &principal) {
            (Action::Status | Action::Policy | Action::StopIfIdle, _) => Access::ControlPlane,
            (
                Action::Inspect { target } | Action::Read { target },
                Principal::TerminalPrincipal(id),
            ) if target == "@current" => Access::Current(id),
            _ => Access::Workspace,
        };
        if !principal.allows(access, self.store.policy()) {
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
        match action {
            Action::Status => Ok(json!({"state":"ready","env_id":self.hello.env_id,
                "instance_id":self.hello.instance_id,"host_id":self.store.host_id(),
                "active":self.live.len(),"policy_error":self.store.policy_error(),
                "storage_fault":self.store.is_faulted()})),
            Action::Policy => Ok(
                json!({"policy":self.store.policy(),"policy_rev":self.store.policy_rev(),
                "auth_epoch":self.store.auth_epoch(),"policy_error":self.store.policy_error()}),
            ),
            Action::Receipt { id } => self.requests.lookup(id),
            Action::Groups => Ok(json!({"groups":self.store.workspace().list_groups()})),
            Action::List => Ok(
                json!({"terminals":self.live.keys().collect::<Vec<_>>(),"instance_id":self.hello.instance_id}),
            ),
            Action::StopIfIdle => {
                if self.connections != 1 || !self.live.is_empty() {
                    return Err(LoomError::new(ErrorCode::Busy, "work_or_clients"));
                }
                self.draining = true;
                Ok(json!({"state":"draining"}))
            }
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
                let id = format!("t_{}_{}", self.hello.instance_id, Uuid::now_v7());
                let mut next = self.store.workspace().clone();
                if !background {
                    next.add_tab(Tab::terminal(id.clone(), format!("pane_{id}"), id.clone()))
                        .map_err(|code| LoomError::new(code, "layout_rejected"))?;
                }
                let terminal = Terminal::spawn(argv, cwd)?;
                self.live.insert(id.clone(), terminal);
                let storage_err = if !background {
                    self.store.save_workspace(&next).err()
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
            _ => self.terminal(action, principal),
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
            return Err(LoomError::new(ErrorCode::ResultExpired, "result_evicted"));
        }
        Err(missing())
    }
}
