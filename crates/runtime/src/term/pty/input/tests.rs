//! Exercise the production PTY writer, without the R0 writer replacement.
use std::{
    io::ErrorKind,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

use crate::term::{
    graphics::r0_views::{child, stop, wait_for},
    pty::{CommitCheck, CommitDenial, InputOutcome},
    views::Views,
};

const WAIT: Duration = Duration::from_secs(10);

#[test]
fn native_fence_rejects_pending_input_and_old_resize_after_regrant() {
    let pty = child();
    let record = crate::term::Record {
        state: crate::term::State::Done,
        kind: None,
        progress: None,
        app: None,
        title: None,
        msg: None,
    };
    pty.metadata
        .lock()
        .unwrap()
        .records
        .report("job".to_owned(), record.clone(), None);
    let views = Views::new(&pty);
    let old = views.snapshot(&pty, "viewer").unwrap();
    let live = Arc::new(AtomicBool::new(true));
    let gate = Arc::clone(&live);
    let (send, started) = mpsc::sync_channel(1);
    let (release, receive) = mpsc::sync_channel(1);
    let receive = Mutex::new(receive);
    let first = pty
        .submit_input(
            b"wrong".to_vec(),
            Arc::new(move || {
                send.send(std::thread::current().name().unwrap().to_owned())
                    .unwrap();
                receive.lock().unwrap().recv_timeout(WAIT).unwrap();
                gate.load(Ordering::Acquire)
                    .then_some(())
                    .ok_or(CommitDenial::ControlRevoked)
            }),
        )
        .unwrap();
    let name = started.recv_timeout(WAIT).unwrap();
    #[cfg(windows)]
    assert_eq!(name, "alacritty-tty-writer-thread");
    #[cfg(unix)]
    assert_eq!(name, "loomterm-pty");
    let old_gate: CommitCheck = {
        let live = Arc::clone(&live);
        Arc::new(move || {
            live.load(Ordering::Acquire)
                .then_some(())
                .ok_or(CommitDenial::ControlRevoked)
        })
    };
    let queued = pty.submit_key("x", 0, Arc::clone(&old_gate)).unwrap();
    // A mode reset must also fence mouse bytes with an otherwise valid lease.
    pty.metadata.lock().unwrap().mouse.apply(1000, true);
    let mouse = views
        .submit_mouse(
            &pty,
            "viewer",
            loom_api::MouseInput {
                column: 0,
                row: 0,
                revision: old.revision,
                modifiers: 0,
                gesture: loom_api::MouseGesture::Wheel {
                    steps: 1,
                    alternate: false,
                },
            },
            Arc::new(|| Ok(())),
        )
        .unwrap()
        .unwrap();
    pty.with_metadata(|m| m.mouse_epoch.fetch_add(1, Ordering::Release));
    live.store(false, Ordering::Release);
    let barrier = pty.input_barrier().unwrap();
    release.send(()).unwrap();
    assert_eq!(barrier.wait(WAIT), InputOutcome::Committed { bytes: 0 });
    for receipt in [first, queued, mouse] {
        assert_eq!(
            receipt.wait(WAIT),
            InputOutcome::Denied {
                reason: CommitDenial::ControlRevoked,
                bytes: 0
            }
        );
    }
    let err = views
        .resize_with_check(&pty, "viewer", 52, 9, old_gate)
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::PermissionDenied);
    assert_eq!(
        err.get_ref().unwrap().downcast_ref::<CommitDenial>(),
        Some(&CommitDenial::ControlRevoked)
    );
    assert_eq!(views.snapshot(&pty, "viewer").unwrap().columns, old.columns);
    let fresh: CommitCheck = Arc::new(|| Ok(()));
    let receipt = pty
        .submit_input(b"fresh".to_vec(), Arc::clone(&fresh))
        .unwrap();
    views
        .resize_with_check(&pty, "viewer", 52, 9, Arc::clone(&fresh))
        .unwrap();
    assert_eq!(
        receipt.wait(Duration::ZERO),
        InputOutcome::Committed { bytes: 5 }
    );
    assert_eq!(views.snapshot(&pty, "viewer").unwrap().columns, 52);
    assert_eq!(
        pty.submit_key("enter", 0, fresh).unwrap().wait(WAIT),
        InputOutcome::Committed { bytes: 1 }
    );
    wait_for(&pty, "DONE_fresh!");
    pty.try_protocol_reply(b"reply".to_vec(), 65536).unwrap();
    assert_eq!(
        pty.input_barrier().unwrap().wait(WAIT),
        InputOutcome::Committed { bytes: 0 }
    );
    pty.with_metadata(|metadata| {
        assert!(
            metadata
                .records
                .iter()
                .any(|(id, item)| id == "job" && item == &record)
        );
    });
    stop(&pty);
}

#[test]
fn native_commit_rechecks_authority_between_chunks_and_reports_progress() {
    let pty = child();
    let checks = AtomicUsize::new(0);
    let receipt = pty
        .submit_input(
            vec![b'x'; 65536],
            Arc::new(move || {
                if checks.fetch_add(1, Ordering::Relaxed) == 0 {
                    Ok(())
                } else {
                    Err(CommitDenial::AccessDenied)
                }
            }),
        )
        .unwrap();
    let fence = pty.input_barrier().unwrap();
    assert!(matches!(
        receipt.wait(WAIT),
        InputOutcome::Denied {
            reason: CommitDenial::AccessDenied,
            bytes: 1..=4096
        }
    ));
    assert_eq!(fence.wait(WAIT), InputOutcome::Committed { bytes: 0 });
    stop(&pty);
}
