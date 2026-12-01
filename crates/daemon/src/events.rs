use std::{
    collections::VecDeque,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use crate::protocol::{Event, EventKind, Reply, TerminalState};

const RETAINED: usize = 256;
const PAGE_SIZE: usize = 8;
const WAITERS: usize = 2;

#[derive(Default)]
pub(crate) struct Journal {
    state: Mutex<State>,
    updated: Condvar,
    waiting: AtomicUsize,
}

#[derive(Default)]
struct State {
    sequence: u64,
    events: VecDeque<Event>,
}

impl Journal {
    pub(crate) fn push(
        &self,
        terminal: Option<String>,
        kind: EventKind,
        state: Option<TerminalState>,
    ) {
        let mut journal = self.state.lock().unwrap();
        journal.sequence += 1;
        let sequence = journal.sequence;
        if journal.events.len() == RETAINED {
            journal.events.pop_front();
        }
        journal.events.push_back(Event {
            sequence,
            terminal,
            kind,
            state,
        });
        self.updated.notify_all();
    }

    pub(crate) fn read(&self, after: u64, wait_ms: u32) -> Reply {
        let mut state = self.state.lock().unwrap();
        if wait_ms != 0 && state.sequence == after {
            if self
                .waiting
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    (n < WAITERS).then_some(n + 1)
                })
                .is_err()
            {
                return Reply::Error {
                    code: -32001,
                    message: "event wait slots are occupied".into(),
                };
            }
            let wait = Duration::from_millis(u64::from(wait_ms.min(750)));
            state = self
                .updated
                .wait_timeout_while(state, wait, |state| state.sequence == after)
                .unwrap()
                .0;
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        }
        if after > state.sequence
            || state
                .events
                .front()
                .is_some_and(|event| event.sequence - 1 > after)
        {
            return Reply::Events {
                events: Vec::new(),
                next: state.sequence,
                resync: true,
            };
        }
        let start = state.events.len() - (state.sequence - after) as usize;
        let events: Vec<_> = state
            .events
            .iter()
            .skip(start)
            .take(PAGE_SIZE)
            .cloned()
            .collect();
        let next = events.last().map_or(after, |event| event.sequence);
        Reply::Events {
            events,
            next,
            resync: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_cursor_requests_resync_then_tracks_new_events() {
        let journal = Journal::default();
        for _ in 0..=RETAINED {
            journal.push(None, EventKind::Surface, None);
        }
        let Reply::Events {
            events,
            next,
            resync,
        } = journal.read(0, 0)
        else {
            panic!("missing event page")
        };
        assert!(events.is_empty() && resync);
        journal.push(Some("terminal".into()), EventKind::Created, None);
        let Reply::Events {
            events,
            next: updated,
            resync,
        } = journal.read(next, 0)
        else {
            panic!("missing event page")
        };
        assert!(!resync);
        assert_eq!(events[0].terminal.as_deref(), Some("terminal"));
        assert_eq!(updated, next + 1);
    }
}
