use crate::{AgentFact, AgentStateRecord};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentFilter {
    All,
    Attention,
    Waiting,
    Failed,
    UnreadDone,
}

impl AgentFilter {
    pub fn matches(self, r: &AgentStateRecord) -> bool {
        use AgentFact::*;
        match self {
            Self::All => true,
            Self::Attention => r.fact == Blocked || (matches!(r.fact, Done | Error) && r.unread()),
            Self::Waiting => r.fact == Blocked,
            Self::Failed => r.fact == Error,
            Self::UnreadDone => r.fact == Done && r.unread(),
        }
    }

    /// Pass session identities as (terminal_id, session_id). Layout order
    /// breaks ties deterministically after filtering.
    pub fn representative<'a>(
        self,
        sessions: impl IntoIterator<Item = &'a AgentStateRecord>,
        previous: Option<(&str, &str)>,
        last_focused: Option<(&str, &str)>,
    ) -> Option<&'a AgentStateRecord> {
        use AgentFact::*;
        sessions
            .into_iter()
            .filter(|r| self.matches(r))
            .min_by_key(|r| {
                let identity = Some((r.terminal_id.as_str(), r.session_id.as_str()));
                match r.fact {
                    Blocked if previous == identity => (0, 0),
                    Blocked => (1, r.updated_at),
                    Error if r.unread() => (2, u64::MAX - r.updated_at),
                    Done if r.unread() => (3, u64::MAX - r.updated_at),
                    Working if last_focused == identity => (4, 0),
                    Working => (5, 0),
                    Error => (6, 0),
                    Idle | Unknown | Done => (7, 0),
                }
            })
    }
}
