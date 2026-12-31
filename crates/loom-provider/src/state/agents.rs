//! Session identity belongs to the Provider. A shell command gives an
//! observable session boundary even if the reporter never sends a final fact.
use super::*;
use crate::transport::Lease;
use loom_core::{
    AgentFact, AgentSession, AgentSignal, FocusBinding, FocusReport, FocusTracker, ReadKey,
    StateSource,
};
use loomterm_runtime::term::{
    RuntimeAgentEvent, RuntimeAgentFact,
    agent_signals::{REASON_LIMIT, TASK_LIMIT},
};

struct Focus {
    binding: FocusBinding,
    tracker: FocusTracker,
    view_id: String,
    lease: Lease,
}

fn matches_layout(workspace: &Workspace, binding: &FocusBinding) -> bool {
    let Some(tab) = workspace.tabs.iter().find(|t| t.id == binding.tab_id) else {
        return false;
    };
    let mut matched = false;
    let result = tab.layout.visit(&mut |p| {
        matched |= p.id == binding.pane_id && layout::terminal(p) == binding.terminal_id;
        Ok::<(), ()>(())
    });
    result.is_ok() && matched
}

#[derive(Default)]
pub(super) struct Agents {
    sessions: BTreeMap<String, AgentSession>,
    current: BTreeMap<String, (Option<u64>, String)>,
    focus: Option<Focus>,
    started: Option<Instant>,
    epochs: BTreeMap<String, (Lease, u64)>,
    ended: VecDeque<String>,
}

impl Agents {
    fn now(&mut self) -> u64 {
        self.started
            .get_or_insert_with(Instant::now)
            .elapsed()
            .as_millis() as u64
    }

    fn apply(&mut self, target: &str, command: Option<u64>, mut signal: AgentSignal) -> bool {
        let now = self.now();
        if let Some((previous, _)) = self.current.get(target)
            && *previous != command
        {
            self.end(target);
        }
        let (_, id) = self
            .current
            .entry(target.into())
            .or_insert_with(|| (command, format!("s_{}", Uuid::now_v7())));
        signal.session_id.clone_from(id);
        let session = self
            .sessions
            .entry(id.clone())
            .or_insert_with(|| AgentSession::new(target.into(), id.clone()));
        let focus = self
            .focus
            .as_ref()
            .filter(|f| f.lease.live())
            .map(|f| &f.tracker);
        session.apply(signal, now, focus)
    }

    fn end(&mut self, target: &str) {
        let now = self.now();
        if let Some((_, id)) = self.current.remove(target) {
            self.sessions.get_mut(&id).unwrap().end(now);
            self.ended.push_back(id);
            if self.ended.len() > RESULT_LIMIT
                && let Some(expired) = self.ended.pop_front()
            {
                self.sessions.remove(&expired);
            }
        }
    }

    fn event(&mut self, target: &str, event: RuntimeAgentEvent) -> bool {
        match event {
            RuntimeAgentEvent::Report { command_id, report } => self.apply(
                target,
                command_id,
                AgentSignal {
                    terminal_id: target.into(),
                    session_id: String::new(),
                    task_id: report.task_id,
                    source_seq: report.source_seq,
                    reason: report.reason,
                    source: StateSource::L2Osc,
                    fact: match report.fact {
                        RuntimeAgentFact::Working => AgentFact::Working,
                        RuntimeAgentFact::Blocked => AgentFact::Blocked,
                        RuntimeAgentFact::Error => AgentFact::Error,
                        RuntimeAgentFact::Done => AgentFact::Done,
                        RuntimeAgentFact::Idle => AgentFact::Idle,
                        RuntimeAgentFact::Unknown => AgentFact::Unknown,
                    },
                },
            ),
            RuntimeAgentEvent::CommandEnded { command_id } => {
                if self
                    .current
                    .get(target)
                    .is_some_and(|(id, _)| *id == Some(command_id))
                {
                    self.end(target);
                    return true;
                }
                false
            }
            RuntimeAgentEvent::Gap => {
                self.end(target);
                true
            }
        }
    }

    pub(super) fn invalidate(&mut self, lease_id: &str, view_id: &str) {
        if self
            .focus
            .as_ref()
            .is_some_and(|f| f.lease.id == lease_id && f.view_id == view_id)
        {
            self.focus = None;
        }
    }
}

impl State {
    pub(super) fn poll_agents(&mut self) {
        self.agents.epochs.retain(|_, (lease, _)| lease.live());
        if self.agents.focus.is_some() && self.focused_terminal().is_none() {
            self.agents.focus = None;
        }
        for (id, terminal) in &self.live {
            for event in terminal.pty.take_agent_events() {
                if self.agents.event(id, event) {
                    self.journal.publish("agent", id, None);
                }
            }
        }
    }

    pub(super) fn end_agents(&mut self, id: &str) {
        // The reader can have emitted a last report between tick and shutdown.
        for event in self.live[id].pty.take_agent_events() {
            if self.agents.event(id, event) {
                self.journal.publish("agent", id, None);
            }
        }
        self.agents.end(id);
    }

    pub(super) fn focused_terminal(&self) -> Option<String> {
        let f = self.agents.focus.as_ref()?;
        (f.lease.live() && matches_layout(self.workspace(), &f.binding))
            .then(|| f.binding.terminal_id.clone())
    }

    pub(super) fn agent_focus(
        &mut self,
        lease: &Lease,
        view_id: &str,
        target: &str,
        report: &FocusReport,
        presented: &ReadKey,
    ) -> Response {
        let denied = || LoomError::new(ErrorCode::AccessDenied, "focus_binding");
        if !lease.live()
            || lease.id != report.gui_lease_id
            || presented.terminal_id != target
            || report.window_id.is_empty()
        {
            return Err(denied());
        }
        let (_, floor) = self
            .agents
            .epochs
            .entry(lease.id.clone())
            .or_insert_with(|| (lease.clone(), 0));
        if report.focus_epoch <= *floor {
            return Err(denied());
        }
        *floor = report.focus_epoch;
        self.agents.invalidate(&lease.id, view_id);
        let binding = FocusBinding {
            gui_lease_id: lease.id.clone(),
            window_id: report.window_id.clone(),
            tab_id: report.tab_id.clone().unwrap_or_default(),
            pane_id: report.pane_id.clone().unwrap_or_default(),
            terminal_id: target.into(),
            session_id: presented.session_id.clone(),
        };
        if !matches_layout(self.workspace(), &binding)
            || !report.window_focused
            || !report.surface_ready
            || report.modal_occluded
        {
            return Ok(json!({"consumed":false}));
        }
        // A plain Shell has no publication to acknowledge. Keep its verified
        // pane focus for @focused but never mark a future session as read.
        if presented.session_id.is_empty() && presented.published_epoch == 0 {
            self.agents.focus = Some(Focus {
                binding,
                tracker: FocusTracker::default(),
                view_id: view_id.into(),
                lease: lease.clone(),
            });
            return Ok(json!({"consumed":false}));
        }
        let session = self
            .agents
            .sessions
            .get_mut(&presented.session_id)
            .ok_or_else(denied)?;
        if session.record().read_key() != *presented {
            return Err(denied());
        }
        let mut tracker = FocusTracker::default();
        tracker.bind(binding.clone(), 0);
        let consumed = tracker.report(report, presented, session);
        self.agents.focus = Some(Focus {
            binding,
            tracker,
            view_id: view_id.into(),
            lease: lease.clone(),
        });
        if consumed {
            self.journal.publish("agent_read", target, None);
        }
        Ok(json!({"consumed":consumed}))
    }

    pub(super) fn agent_action(&mut self, action: &Action, principal: &Principal) -> Response {
        self.poll_agents();
        let stale = || LoomError::new(ErrorCode::Conflict, "stale_agent_report");
        match action {
            Action::AgentList { target } => {
                let fixed = target
                    .as_ref()
                    .map(|t| self.resolve(principal, t))
                    .transpose()?;
                let records: Vec<_> = self
                    .agents
                    .sessions
                    .values()
                    .map(AgentSession::record)
                    .filter(|r| fixed.as_ref().is_none_or(|id| id == &r.terminal_id))
                    .collect();
                Ok(json!({"agents":records,"cursor":self.cursor()}))
            }
            Action::AgentMarkRead {
                target,
                session_id,
                published_epoch,
            } => {
                let id = self.resolve(principal, target)?;
                let key = ReadKey {
                    terminal_id: id.clone(),
                    session_id: session_id.clone(),
                    published_epoch: *published_epoch,
                };
                let session = self
                    .agents
                    .sessions
                    .get_mut(session_id)
                    .ok_or_else(layout::missing)?;
                if session.record().read_key() != key {
                    return Err(stale());
                }
                let changed = session.mark_read(&key);
                if changed {
                    self.journal.publish("agent_read", &id, None);
                }
                Ok(json!({"consumed":changed}))
            }
            Action::AgentEmit {
                target,
                fact,
                task_id,
                source_seq,
                reason,
            } => {
                let id = self.resolve(principal, target)?;
                let valid = |s: &str, limit| {
                    !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
                };
                if !valid(reason, REASON_LIMIT)
                    || task_id.as_ref().is_some_and(|s| !valid(s, TASK_LIMIT))
                {
                    return Err(LoomError::new(ErrorCode::Conflict, "agent_fields"));
                }
                let command = self
                    .live
                    .get(&id)
                    .ok_or_else(layout::missing)?
                    .pty
                    .shell_commands()
                    .snapshot()
                    .active;
                if !self.agents.apply(
                    &id,
                    command,
                    AgentSignal {
                        terminal_id: id.clone(),
                        session_id: String::new(),
                        task_id: task_id.clone(),
                        source_seq: *source_seq,
                        fact: *fact,
                        reason: Some(reason.clone()),
                        source: StateSource::L1Emit,
                    },
                ) {
                    return Err(stale());
                }
                self.journal.publish("agent", &id, None);
                let record = self.agents.sessions[&self.agents.current[&id].1].record();
                Ok(json!({"agent":record}))
            }
            _ => Err(layout::missing()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loomterm_runtime::term::RuntimeAgentReport;

    #[test]
    fn matching_exit_releases_l1_and_next_command_accepts_l2() {
        let mut agents = Agents::default();
        let l1 = |task: &str, seq| AgentSignal {
            terminal_id: "t".into(),
            session_id: String::new(),
            task_id: Some(task.into()),
            source_seq: Some(seq),
            reason: Some("approval".into()),
            fact: AgentFact::Working,
            source: StateSource::L1Emit,
        };
        let l2 = |id| RuntimeAgentEvent::Report {
            command_id: Some(id),
            report: RuntimeAgentReport {
                fact: RuntimeAgentFact::Done,
                task_id: Some("second".into()),
                source_seq: Some(18),
                reason: None,
            },
        };
        assert!(agents.apply("t", Some(2), l1("first", 1)));
        assert!(agents.apply("t", Some(2), l1("second", 2)));
        for stale in [l1("first", 3), l1("second", 1)] {
            assert!(!agents.apply(
                "t",
                Some(2),
                AgentSignal {
                    fact: AgentFact::Done,
                    ..stale
                }
            ));
            assert_eq!(
                agents.sessions[&agents.current["t"].1].record().fact,
                AgentFact::Working
            );
        }
        assert!(!agents.apply("t", Some(2), l1("first", 3)));
        assert!(agents.apply(
            "t",
            Some(2),
            AgentSignal {
                fact: AgentFact::Blocked,
                ..l1("second", 4)
            }
        ));
        let old = agents.current["t"].1.clone();
        assert!(!agents.event("t", l2(2)));
        assert!(!agents.event("t", RuntimeAgentEvent::CommandEnded { command_id: 1 }));
        assert_eq!(agents.sessions[&old].record().fact, AgentFact::Blocked);
        assert!(agents.event("t", RuntimeAgentEvent::CommandEnded { command_id: 2 }));
        assert_eq!(agents.sessions[&old].binding(), None);
        assert_eq!(agents.sessions[&old].record().fact, AgentFact::Idle);
        assert!(agents.event("t", l2(3)));
        let new = &agents.current["t"].1;
        assert_ne!(&old, new);
        assert!(agents.sessions[new].record().unread());
    }
}
