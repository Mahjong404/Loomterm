use super::*;
use loom_protocol::Result;

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Ready,
    IfIdle(Instant),
    Wait(Instant),
    Terminate(Instant),
    Failed,
    Closed,
}

fn stopping() -> LoomError {
    LoomError::new(ErrorCode::ProviderStopping, "draining")
}
fn conflict() -> LoomError {
    LoomError::new(ErrorCode::Conflict, "invalid_drain_transition")
}

impl State {
    #[cfg(windows)]
    pub(crate) fn coordinate_install(&mut self, request: loom_platform::install::UpdateRequest) {
        if !request.authorized(self.live.values().map(|t| &t.origin)) {
            return;
        }
        // Only an explicit request may enter Wait. Leave ongoing drains and
        // failed storage untouched. The updater has no termination authority.
        let status = if request.drain() && matches!(self.phase, Phase::Ready | Phase::IfIdle(_)) {
            self.stop(&Action::StopWait)
                .unwrap_or_else(|_| self.status())
        } else {
            self.status()
        };
        request.finish(json!({
            "env_id":status["env_id"], "active":status["active"],
            "state":status["state"], "drain":status["drain"],
            "desktop_pid":status["desktop_pid"], "storage_fault":status["storage_fault"]
        }));
    }

    fn transition(&mut self, next: Phase) {
        self.phase = next;
        self.journal.publish("drain", "", None);
    }

    pub fn terminating(&self) -> bool {
        matches!(self.phase, Phase::Terminate(_))
    }
    pub fn closed(&self) -> bool {
        matches!(self.phase, Phase::Closed)
    }
    pub(super) fn status(&self) -> serde_json::Value {
        #[cfg(windows)]
        let desktop_pid = self.views.desktop_pid();
        #[cfg(not(windows))]
        let desktop_pid: Option<u32> = None;
        let desired = self.store.policy().provider.mode;
        let (name, reason) = match self.phase {
            Phase::Ready => ("ready", None),
            Phase::IfIdle(_) => ("draining", Some("if_idle")),
            Phase::Wait(_) => ("draining", Some("wait")),
            Phase::Terminate(_) => ("draining", Some("terminate")),
            Phase::Failed => ("drain_failed", None),
            Phase::Closed => ("stopped", None),
        };
        json!({"state":name,"drain":reason,"env_id":self.hello.env_id,
        "instance_id":self.hello.instance_id,"host_id":self.store.host_id(),
        "provider_mode":self.mode,"pending_mode":(self.mode!=desired).then_some(desired),
        "active":self.live.len(),"active_clients":self.connections.saturating_sub(1),
        "tray_visible":self.tray_visible,
        "desktop_pid":desktop_pid,
        "surviving_ids":self.live.keys().collect::<Vec<_>>(),
        "policy_error":self.store.policy_error(),"storage_fault":self.store.is_faulted(),
        "layout_saved":self.unsaved.is_none(),"storage_err":self.storage_error})
    }

    pub(crate) fn admit(&mut self, action: &Action) -> Result<()> {
        let create = matches!(
            action,
            Action::New { .. } | Action::PaneSplit { .. } | Action::Handoff { .. }
        );
        let attach = matches!(
            action,
            Action::Attach { .. } | Action::AttachView { .. } | Action::Subscribe { .. }
        );
        match self.phase {
            Phase::Closed => return Err(stopping()),
            Phase::IfIdle(_) if create => {
                self.transition(Phase::Ready);
                self.idle = Instant::now();
            }
            Phase::Wait(_) | Phase::Failed if create || matches!(action, Action::Run { .. }) => {
                return Err(stopping());
            }
            Phase::Terminate(_)
                if create
                    || attach
                    || matches!(
                        action,
                        Action::Interrupt { .. }
                            | Action::Run { .. }
                            | Action::TerminalKey { .. }
                            | Action::Send { .. }
                            | Action::Resize { .. }
                            | Action::Key { .. }
                            | Action::Mouse { .. }
                            | Action::Paste { .. }
                    ) =>
            {
                return Err(stopping());
            }
            _ => {}
        }
        if create
            && self.mode == ProviderMode::Local
            && self.store.policy().provider.mode != self.mode
        {
            return Err(stopping());
        }
        if create && self.store.is_faulted() {
            return Err(LoomError::new(ErrorCode::StorageFault, "storage_read_only"));
        }
        Ok(())
    }

    pub(super) fn advance_drain(&mut self) {
        let empty = self.live.is_empty();
        let now = Instant::now();
        match self.phase {
            Phase::Ready
                if self.mode == ProviderMode::Service
                    && self.connections == 0
                    && empty
                    && self.idle.elapsed().as_secs()
                        >= self.store.policy().provider.idle_exit_secs =>
            {
                self.transition(Phase::IfIdle(now));
            }
            Phase::Wait(_) if self.store.is_faulted() => self.transition(Phase::Failed),
            Phase::Wait(deadline) | Phase::Terminate(deadline) if !empty && now >= deadline => {
                self.transition(Phase::Failed)
            }
            _ => {}
        }
    }

    /// Called only by the admission owner, after dispatching the queue.
    /// No accepts occur between the successful commit and listener drop.
    pub fn settle(&mut self) {
        if !self.live.is_empty() {
            return;
        }
        match self.phase {
            Phase::IfIdle(start)
                if self.connections == 0 && start.elapsed() >= Duration::from_millis(30) => {}
            Phase::Wait(_) | Phase::Terminate(_) => {}
            _ => return,
        }
        match self.store.mark_stopped() {
            Ok(()) => self.transition(Phase::Closed),
            Err(e) => {
                self.storage_error.get_or_insert(e);
                self.transition(Phase::Failed);
            }
        }
    }

    pub fn terminate(&mut self) {
        for t in self.live.values_mut() {
            t.stop();
        }
        self.transition(Phase::Terminate(Instant::now() + Duration::from_secs(10)));
    }

    pub(super) fn stop(&mut self, a: &Action) -> Response {
        match a {
            Action::StopIfIdle => {
                if !self.live.is_empty() || self.connections > 1 {
                    return Err(LoomError::new(ErrorCode::Busy, "work_or_clients"));
                }
                if !matches!(self.phase, Phase::Ready | Phase::IfIdle(_)) {
                    return Err(stopping());
                }
                self.transition(Phase::IfIdle(Instant::now()));
            }
            Action::StopWait if matches!(self.phase, Phase::Ready | Phase::IfIdle(_)) => {
                self.transition(Phase::Wait(Instant::now() + Duration::from_secs(300)));
            }
            Action::StopCancel if matches!(self.phase, Phase::Wait(_) | Phase::Failed) => {
                self.transition(Phase::Ready);
                self.idle = Instant::now();
            }
            Action::StopTerminate => self.terminate(),
            Action::StopRetry if self.store.is_faulted() || matches!(self.phase, Phase::Failed) => {
                if self.store.is_faulted() {
                    let w = self.workspace().clone();
                    self.store.retry_workspace(&w)?;
                    self.unsaved = None;
                    self.storage_error = None;
                }
                if matches!(self.phase, Phase::Failed) {
                    self.transition(Phase::Wait(Instant::now() + Duration::from_secs(300)));
                }
            }
            // An explicit exit leaves the crash marker intact on failed storage.
            Action::StopForce if matches!(self.phase, Phase::Failed) && self.live.is_empty() => {
                self.transition(Phase::Closed)
            }
            _ => return Err(conflict()),
        }
        Ok(self.status())
    }
}
