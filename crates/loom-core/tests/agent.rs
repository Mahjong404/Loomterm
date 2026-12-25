use loom_core::{AgentFact::*, AgentFilter::*, StateSource::*, *};

fn session() -> AgentSession {
    AgentSession::new("t".into(), "s".into())
}

fn event(task: &str, source: StateSource, seq: u64, fact: AgentFact) -> AgentSignal {
    AgentSignal {
        terminal_id: "t".into(),
        session_id: "s".into(),
        task_id: Some(task.into()),
        source_seq: Some(seq),
        fact,
        reason: None,
        source,
    }
}

#[test]
fn task_order_binding_and_fallback_exit() {
    for source in [L1Emit, L2Osc] {
        let mut s = session();
        let apply = |s: &mut AgentSession, signal| s.apply(signal, 1, None);
        assert!(apply(&mut s, event("a", source, 1, Working)));
        assert!(apply(&mut s, event("a", source, 2, Done)));
        assert!(s.record().unread());
        assert!(apply(&mut s, event("b", source, 3, Working)));
        assert!(!s.record().unread());
        let state = s.record().clone();
        for stale in [
            event("a", source, 5, Error),
            event("a", source, 6, Working),
            event("b", source, 2, Error),
            event("b", source, 3, Done),
            event("unknown", source, 7, Blocked),
            AgentSignal {
                task_id: None,
                ..event("b", source, 8, Done)
            },
            AgentSignal {
                source_seq: None,
                ..event("b", source, 8, Error)
            },
            AgentSignal {
                session_id: "previous".into(),
                ..event("b", source, 8, Done)
            },
            event("b", L4Heuristic, 100, Working),
            event("b", L3Shell, 100, Idle),
        ] {
            assert!(!apply(&mut s, stale));
            assert_eq!(s.record(), &state);
        }
        assert!(apply(&mut s, event("b", source, 4, Blocked)));
        if source == L1Emit {
            assert!(!apply(&mut s, event("b", L2Osc, 99, Done)))
        }
        assert!(!s.expire_idle(u64::MAX));
        assert!(!s.task_exited("previous", "b", 3));
        assert!(!s.task_exited("s", "a", 3));
        assert_eq!(s.record().fact, Blocked);
        assert!(s.task_exited("s", "b", 4));
        assert_eq!(s.record().fact, Idle);
        assert!(!apply(&mut s, event("b", source, 9, Working)));
        assert_eq!(s.binding(), Some(source));
        s.end(5);
        assert!(s.binding().is_none());
        assert!(!apply(&mut s, event("c", source, 10, Working)));
    }
}

#[test]
fn source_sequences_are_independent_and_heuristics_never_guess_a_result() {
    let mut s = session();
    assert!(!s.apply(event("a", L4Heuristic, 1, Done), 1, None));
    assert!(s.apply(event("a", L2Osc, 99, Working), 2, None));
    assert!(s.apply(event("a", L1Emit, 1, Error), 3, None));
    assert!(!s.apply(event("a", L2Osc, 100, Done), 4, None));
    assert!(s.apply(event("a", L1Emit, 2, Working), 5, None));
    assert!(!s.record().unread());
    assert!(s.expire_idle(42));
    assert_eq!(s.record().fact, Unknown);
}

fn binding() -> FocusBinding {
    FocusBinding {
        gui_lease_id: "lease".into(),
        window_id: "w".into(),
        tab_id: "tab".into(),
        pane_id: "p".into(),
        terminal_id: "t".into(),
        session_id: "s".into(),
    }
}
fn report(epoch: u64) -> FocusReport {
    FocusReport {
        gui_lease_id: "lease".into(),
        window_id: "w".into(),
        tab_id: Some("tab".into()),
        pane_id: Some("p".into()),
        window_focused: true,
        modal_occluded: false,
        surface_ready: true,
        focus_epoch: epoch,
    }
}

#[test]
fn focus_requires_a_live_matching_visible_binding_and_publication() {
    for mask in 0..8 {
        let mut s = session();
        let mut focus = FocusTracker::default();
        focus.bind(binding(), 0);
        let mut r = report(1);
        r.window_focused = mask & 1 != 0;
        r.modal_occluded = mask & 2 != 0;
        r.surface_ready = mask & 4 != 0;
        assert!(s.apply(event("a", L1Emit, 1, Done), 1, None));
        let first = s.record().read_key();
        assert_eq!(focus.report(&r, &first, &mut s), mask == 5);
        assert!(s.apply(event("a", L1Emit, 2, Error), 2, Some(&focus)));
        assert_eq!(s.record().unread(), mask != 5);
        focus.invalidate();
        assert!(s.apply(event("a", L1Emit, 3, Done), 3, Some(&focus)));
        assert!(s.record().unread());
        let newest = s.record().read_key();
        assert!(!s.mark_read(&first));
        assert!(!s.mark_read(&ReadKey {
            terminal_id: "x".into(),
            ..newest.clone()
        }));
        assert!(!s.mark_read(&ReadKey {
            session_id: "x".into(),
            ..newest.clone()
        }));
        assert!(s.record().unread());
        assert!(s.mark_read(&newest));
        assert!(!s.mark_read(&newest));
    }
}

#[test]
fn stale_focus_and_pane_rebind_cannot_consume_new_work() {
    let mut focus = FocusTracker::default();
    focus.bind(binding(), 2);
    let mut s = session();
    s.apply(event("a", L2Osc, 1, Done), 1, None);
    let key = s.record().read_key();
    for r in [
        report(2),
        FocusReport {
            gui_lease_id: "old".into(),
            ..report(3)
        },
        FocusReport {
            window_id: "other".into(),
            ..report(4)
        },
        FocusReport {
            pane_id: None,
            ..report(5)
        },
        FocusReport {
            tab_id: None,
            ..report(6)
        },
        report(5),
    ] {
        assert!(!focus.report(&r, &key, &mut s));
    }
    assert!(s.record().unread());
    focus.bind(
        FocusBinding {
            terminal_id: "other".into(),
            ..binding()
        },
        6,
    );
    assert!(!focus.report(&report(7), &key, &mut s));
    assert!(s.record().unread());
    focus.bind(binding(), 8);
    s.apply(event("b", L2Osc, 2, Working), 2, None);
    s.apply(event("b", L2Osc, 3, Error), 3, None);
    assert!(!focus.report(&report(9), &key, &mut s));
    assert!(s.record().unread());
    assert!(focus.report(&report(10), &s.record().read_key(), &mut s));
}

#[test]
fn all_filters_and_stable_tab_representatives() {
    let make = |id: &str, fact, unread: bool, now| AgentStateRecord {
        terminal_id: id.into(),
        fact,
        published_epoch: 1,
        updated_at: now,
        unread_epoch: unread.then_some(1),
        ..session().record().clone()
    };
    let records = [
        make("oldest", Blocked, false, 1),
        make("stable", Blocked, false, 2),
        make("err", Error, true, 4),
        make("past", Error, true, 3),
        make("done", Done, true, 6),
        make("past_done", Done, true, 5),
        make("focused", Working, false, 7),
        make("working", Working, false, 8),
        make("read", Error, false, 9),
        make("idle", Idle, false, 10),
        make("unknown", Unknown, false, 11),
        make("read_done", Done, false, 12),
    ];
    for (filter, expected) in [
        (All, 12),
        (Attention, 6),
        (Waiting, 2),
        (Failed, 3),
        (UnreadDone, 2),
    ] {
        assert_eq!(
            records.iter().filter(|r| filter.matches(r)).count(),
            expected
        );
    }
    for (filter, skip, expected) in [
        (All, 0, "stable"),
        (Attention, 2, "err"),
        (Failed, 0, "err"),
        (UnreadDone, 0, "done"),
        (All, 6, "focused"),
        (All, 8, "read"),
    ] {
        let selected = filter.representative(
            records[skip..].iter().rev(),
            Some(("stable", "s")),
            Some(("focused", "s")),
        );
        assert_eq!(selected.unwrap().terminal_id, expected);
    }
    assert_eq!(
        Waiting
            .representative(records.iter().rev(), None, None)
            .unwrap()
            .terminal_id,
        "oldest"
    );
    assert!(
        Attention
            .representative(&records[8..], None, None)
            .is_none()
    );
}
