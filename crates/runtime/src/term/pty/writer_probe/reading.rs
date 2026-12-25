//! R0.3g. A per-session publication consumes only explicit confirmation.
//! The legacy aggregate Records::seen clears all finished agents, so this
//! adapter never calls it against the shared Terminal records.
use super::*;
use crate::term::State;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Publication {
    terminal: u32,
    agent: &'static str,
    epoch: u64,
}

pub(super) struct Unread {
    current: Publication,
    pending: bool,
}

impl Unread {
    fn confirm(&mut self, report: Publication, bound: u32) -> bool {
        if report != self.current || report.terminal != bound {
            return false;
        }
        std::mem::take(&mut self.pending)
    }
}

fn unread(d: &Driver) -> bool {
    d.pty.with_metadata(|m| {
        m.records
            .iter()
            .any(|(id, r)| id == "job" && r.state == State::Done)
    })
}

pub(super) fn publish(d: &Driver) -> Unread {
    assert!(unread(d));
    Unread {
        current: Publication {
            // The isolated child PID stands in for the future TerminalId.
            terminal: d.pty.pid,
            agent: "job",
            epoch: d.pty.with_metadata(|m| m.revision()),
        },
        pending: true,
    }
}

pub(super) fn user_input(d: &Driver) {
    assert!(d.pty.user_input(b"c".to_vec()).is_none());
    d.next(6, Result::Written(1));
    assert!(unread(d));
}

pub(super) fn try_user_input(d: &Driver) {
    assert_eq!(
        d.pty.try_user_input(b"no".to_vec(), 1).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    d.pty.try_user_input(b"g".to_vec(), 1).unwrap();
    d.next(7, Result::Written(1));
    assert!(unread(d));
}

pub(super) fn check(d: &Driver, mut work: Unread) {
    // CLI boundary projections: list summary, read Grid, inspect records,
    // watch revision. No v0.1.0 CLI transport exists yet.
    let p = work.current;
    assert_eq!(
        d.pty.with_metadata(|m| m.records.shown().unwrap().1.state),
        State::Done
    );
    assert!(d.has("WRITER_READY"));
    assert!(unread(d));
    assert!(d.pty.with_metadata(|m| m.revision()) >= p.epoch);
    assert!(work.pending);
    let other = p.terminal.wrapping_add(1);
    assert!(!work.confirm(
        Publication {
            epoch: p.epoch.wrapping_sub(1),
            ..p
        },
        p.terminal
    ));
    assert!(!work.confirm(
        Publication {
            agent: "previous",
            ..p
        },
        p.terminal
    ));
    assert!(!work.confirm(
        Publication {
            terminal: other,
            ..p
        },
        other
    ));
    assert!(!work.confirm(p, other));
    assert!(work.confirm(p, p.terminal));
    assert!(!work.confirm(p, p.terminal));
    assert!(unread(d));
}
