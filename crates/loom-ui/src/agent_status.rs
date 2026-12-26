use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentState {
    Working,
    Blocked,
    Error,
    Done,
    Idle,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentFilter {
    All,
    NeedsAttention,
    WaitingForReply,
    Failed,
    UnreadDone,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentSession {
    pub terminal_id: String,
    pub session_id: String,
    pub state: AgentState,
    pub unread: bool,
    pub published_epoch: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FocusReport {
    pub gui_lease_id: String,
    pub focus_epoch: u64,
    pub window_focused: bool,
    pub modal_occluded: bool,
    pub surface_ready: bool,
}

impl FocusReport {
    pub fn trustworthy(&self) -> bool {
        !self.gui_lease_id.is_empty()
            && self.window_focused
            && !self.modal_occluded
            && self.surface_ready
    }
}

pub fn matches_filter(agent: &AgentSession, filter: AgentFilter) -> bool {
    match filter {
        AgentFilter::All => true,
        AgentFilter::NeedsAttention => {
            agent.state == AgentState::Blocked
                || (agent.unread && matches!(agent.state, AgentState::Error | AgentState::Done))
        }
        AgentFilter::WaitingForReply => agent.state == AgentState::Blocked,
        AgentFilter::Failed => agent.state == AgentState::Error,
        AgentFilter::UnreadDone => agent.unread && agent.state == AgentState::Done,
    }
}

#[derive(Default)]
pub struct FocusConsumer {
    epochs: HashMap<(String, String), u64>,
}
impl FocusConsumer {
    pub fn should_consume(&mut self, agent: &AgentSession, report: &FocusReport) -> bool {
        if !report.trustworthy() || report.focus_epoch < agent.published_epoch {
            return false;
        }
        let key = (agent.terminal_id.clone(), agent.session_id.clone());
        if self
            .epochs
            .get(&key)
            .is_some_and(|epoch| *epoch >= report.focus_epoch)
        {
            return false;
        }
        self.epochs.insert(key, report.focus_epoch);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn agent(state: AgentState, unread: bool) -> AgentSession {
        AgentSession {
            terminal_id: "t".into(),
            session_id: "s".into(),
            state,
            unread,
            published_epoch: 3,
        }
    }
    #[test]
    fn attention_excludes_read_errors() {
        assert!(!matches_filter(
            &agent(AgentState::Error, false),
            AgentFilter::NeedsAttention
        ));
        assert!(matches_filter(
            &agent(AgentState::Done, true),
            AgentFilter::NeedsAttention
        ));
    }
    #[test]
    fn focus_consumes_each_epoch_once() {
        let a = agent(AgentState::Done, true);
        let r = FocusReport {
            gui_lease_id: "lease".into(),
            focus_epoch: 3,
            window_focused: true,
            modal_occluded: false,
            surface_ready: true,
        };
        let mut c = FocusConsumer::default();
        assert!(c.should_consume(&a, &r));
        assert!(!c.should_consume(&a, &r));
    }
    #[test]
    fn occluded_report_is_rejected() {
        let a = agent(AgentState::Done, true);
        let r = FocusReport {
            gui_lease_id: "lease".into(),
            focus_epoch: 3,
            window_focused: true,
            modal_occluded: true,
            surface_ready: true,
        };
        assert!(!FocusConsumer::default().should_consume(&a, &r));
    }
}
