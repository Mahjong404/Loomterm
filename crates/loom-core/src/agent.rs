//! A single provider owns each session. No wall-clock sampling, shell parsing
//! or implicit read acknowledgements occur inside the reducer.
use crate::{AgentSessionId, FocusTracker, TerminalId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AgentFact {
    Working,
    Blocked,
    Error,
    Done,
    Idle,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StateSource {
    L1Emit,
    L2Osc,
    L3Shell,
    L4Heuristic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Confidence {
    Authoritative,
    High,
    Low,
}

impl StateSource {
    fn confidence(self) -> Confidence {
        match self {
            Self::L1Emit => Confidence::Authoritative,
            Self::L2Osc | Self::L3Shell => Confidence::High,
            Self::L4Heuristic => Confidence::Low,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentStateRecord {
    pub terminal_id: TerminalId,
    pub session_id: AgentSessionId,
    pub task_id: Option<String>,
    pub source_seq: Option<u64>,
    pub fact: AgentFact,
    pub reason: Option<String>,
    pub source: StateSource,
    pub confidence: Confidence,
    pub published_epoch: u64,
    /// Provider monotonic timestamp, comparable across sessions in one instance.
    pub updated_at: u64,
    pub unread_epoch: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentSignal {
    pub terminal_id: TerminalId,
    pub session_id: AgentSessionId,
    pub task_id: Option<String>,
    pub source_seq: Option<u64>,
    pub fact: AgentFact,
    pub reason: Option<String>,
    pub source: StateSource,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadKey {
    pub terminal_id: TerminalId,
    pub session_id: AgentSessionId,
    pub published_epoch: u64,
}

impl AgentStateRecord {
    pub fn read_key(&self) -> ReadKey {
        ReadKey {
            terminal_id: self.terminal_id.clone(),
            session_id: self.session_id.clone(),
            published_epoch: self.published_epoch,
        }
    }

    pub fn unread(&self) -> bool {
        self.unread_epoch == Some(self.published_epoch)
    }
}

#[derive(Debug)]
pub struct AgentSession {
    record: AgentStateRecord,
    // Sequence numbers belong to a source, never compare L1 with L2.
    sequence: [Option<u64>; 4],
    retired: BTreeSet<String>,
    bound: Option<StateSource>,
    ended: bool,
}

impl AgentSession {
    pub fn new(terminal_id: TerminalId, session_id: AgentSessionId) -> Self {
        Self {
            record: AgentStateRecord {
                terminal_id,
                session_id,
                task_id: None,
                source_seq: None,
                fact: AgentFact::Unknown,
                reason: None,
                source: StateSource::L4Heuristic,
                confidence: Confidence::Low,
                published_epoch: 0,
                updated_at: 0,
                unread_epoch: None,
            },
            sequence: [None; 4],
            retired: BTreeSet::new(),
            bound: None,
            ended: false,
        }
    }

    pub fn record(&self) -> &AgentStateRecord {
        &self.record
    }
    pub fn binding(&self) -> Option<StateSource> {
        self.bound
    }

    pub fn mark_read(&mut self, key: &ReadKey) -> bool {
        let r = &mut self.record;
        if key.terminal_id == r.terminal_id
            && key.session_id == r.session_id
            && key.published_epoch == r.published_epoch
            && r.unread()
        {
            r.unread_epoch = None;
            return true;
        }
        false
    }

    fn accepts(&self, s: &AgentSignal) -> bool {
        use StateSource::*;
        let current = &self.record;
        if self.ended
            || s.terminal_id != current.terminal_id
            || s.session_id != current.session_id
            || s.task_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || self.retired.contains(id))
        {
            return false;
        }
        let previous = self.sequence[s.source as usize];
        if previous.is_some() && s.source_seq <= previous {
            return false;
        }
        match s.source {
            L1Emit => {}
            L2Osc if self.bound == Some(L1Emit) => return false,
            L2Osc => {}
            // Shell signals cannot claim an Agent fact. Matching exits use
            // task_exited and preserve already-published terminal results.
            L3Shell if self.bound.is_some() => return false,
            L3Shell => {}
            L4Heuristic
                if self.bound.is_some()
                    || current.source == L3Shell
                    || !matches!(s.fact, AgentFact::Unknown | AgentFact::Working) =>
            {
                return false;
            }
            L4Heuristic => {}
        }
        if current.task_id.is_some() && current.task_id != s.task_id {
            // A new task must be positively ordered. A result alone cannot
            // establish that an unfamiliar task superseded this one.
            return s.task_id.is_some()
                && s.fact == AgentFact::Working
                && previous.is_some()
                && s.source_seq > previous;
        }
        true
    }

    /// Returns false for stale, ambiguous or unsupported signals.
    pub fn apply(&mut self, s: AgentSignal, now: u64, focus: Option<&FocusTracker>) -> bool {
        if !self.accepts(&s) {
            return false;
        }
        let r = &mut self.record;
        let Some(epoch) = r.published_epoch.checked_add(1) else {
            return false;
        };
        self.sequence[s.source as usize] = s.source_seq;
        if matches!(s.source, StateSource::L1Emit | StateSource::L2Osc) {
            self.bound = Some(s.source)
        }
        let same_task = r.task_id == s.task_id;
        if !same_task && let Some(old) = r.task_id.take() {
            self.retired.insert(old);
        }
        // Repeated Blocked reports do not reset time spent waiting.
        if !(same_task && r.fact == AgentFact::Blocked && s.fact == AgentFact::Blocked) {
            r.updated_at = now;
        }
        r.task_id = s.task_id;
        r.source_seq = s.source_seq;
        r.fact = s.fact;
        r.reason = s.reason;
        r.source = s.source;
        r.confidence = s.source.confidence();
        r.published_epoch = epoch;
        r.unread_epoch = (matches!(r.fact, AgentFact::Error | AgentFact::Done)
            && !focus.is_some_and(|f| f.visible(r)))
        .then_some(epoch);
        true
    }

    fn settle(&mut self, fact: AgentFact, now: u64) -> bool {
        let r = &mut self.record;
        let Some(next) = r.published_epoch.checked_add(1) else {
            return false;
        };
        r.published_epoch = next;
        r.updated_at = now;
        r.fact = fact;
        r.reason = None;
        r.unread_epoch = None;
        true
    }

    pub fn expire_idle(&mut self, now: u64) -> bool {
        if self.ended || self.record.fact != AgentFact::Working {
            return false;
        }
        self.settle(AgentFact::Unknown, now)
    }

    pub fn task_exited(&mut self, session_id: &str, task_id: &str, now: u64) -> bool {
        if self.ended
            || self.record.session_id != session_id
            || self.record.task_id.as_deref() != Some(task_id)
            || !matches!(self.record.fact, AgentFact::Blocked | AgentFact::Working)
        {
            return false;
        }
        self.retired.insert(task_id.to_string());
        self.settle(AgentFact::Idle, now)
    }

    /// A restart creates a new session with a fresh ID. Never recycle this
    /// reducer for a different identity. Preserve unread completed results.
    pub fn end(&mut self, now: u64) {
        self.bound = None;
        self.ended = true;
        if matches!(self.record.fact, AgentFact::Blocked | AgentFact::Working) {
            self.settle(AgentFact::Idle, now);
        }
    }
}
