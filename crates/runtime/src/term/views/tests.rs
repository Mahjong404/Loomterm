use super::*;
use crate::term::graphics::r0_views::{child, input, stop, wait_for};
use alacritty_terminal::vte::ansi::Processor;
use std::time::Duration;

fn output(pty: &Pty, bytes: &[u8]) {
    let mut parser: Processor = Processor::new();
    parser.advance(&mut *pty.term.lock(), bytes);
}

#[test]
fn independent_live_views_survive_reflow_and_report_eviction() {
    let mut pty = child();
    let views = Views::new(&pty);
    for n in 0..12 {
        input(&pty, &format!("line{n}"));
    }
    views.scroll(&pty, "reader", i32::MAX).unwrap();
    let first = views.snapshot(&pty, "reader").unwrap();
    assert!(first.offset > 0);
    let anchor = first
        .rows
        .iter()
        .position(|s| s.contains("DONE_line"))
        .unwrap();
    if anchor > 0 {
        views.scroll(&pty, "reader", -(anchor as i32)).unwrap();
    }
    let saved = views.snapshot(&pty, "reader").unwrap();
    input(&pty, "newer");
    let stable = views.snapshot(&pty, "reader").unwrap();
    let live = views.snapshot(&pty, "controller").unwrap();
    assert!(stable.offset > saved.offset);
    assert_eq!(saved.rows[0], stable.rows[0]);
    assert!(live.rows.iter().any(|s| s.contains("DONE_newer!")));
    assert_eq!(live.offset, 0);
    assert!(views.resize(&mut pty, "missing", 40, 8).is_err());
    assert!(views.resize(&mut pty, "controller", 1, 8).is_err());
    assert_eq!(pty.term.lock().columns(), 64);
    views.resize(&mut pty, "controller", 40, 8).unwrap();
    let resized = views.snapshot(&pty, "reader").unwrap();
    assert_eq!(resized.columns, 40);
    assert!(!resized.anchor_lost);
    assert_eq!(resized.rows[0], saved.rows[0]);
    assert!(
        views
            .paste(&pty, "controller", "old", live.revision)
            .is_err()
    );
    input(&pty, "burst");
    let lost = views.snapshot(&pty, "reader").unwrap();
    assert!(lost.anchor_lost && lost.offset == 0);
    assert!(!views.snapshot(&pty, "controller").unwrap().anchor_lost);
    views.scroll(&pty, "reader", 0).unwrap();
    assert!(!views.snapshot(&pty, "reader").unwrap().anchor_lost);
    views.remove("reader");
    assert!(views.key(&pty, "reader", "a", 0).is_err());
    assert_eq!(pty.term.lock().grid().display_offset(), 0);
    eprintln!(
        "views offset={} -> {}, resized={}, anchor_lost={}",
        saved.offset, stable.offset, resized.columns, lost.anchor_lost
    );
    stop(&pty);
    assert!(views.resize(&mut pty, "controller", 50, 8).is_err());
    assert_eq!(pty.term.lock().columns(), 40);
}

#[test]
fn mode_notifications_can_lag_while_the_authoritative_encoder_keeps_order() {
    let pty = child();
    let views = Views::new(&pty);
    let before = views.snapshot(&pty, "view").unwrap();
    assert!(!before.modes.application_cursor);
    assert!(!before.modes.bracketed_paste);
    // Deliberately do not take another snapshot between the mode changes
    // and input. Capture actual admitted bytes before the console interprets them.
    let capture = pty.capture_input();
    output(&pty, b"\x1b[?1h\x1b[?2004h");
    views.key(&pty, "view", "ArrowUp", 0).unwrap();
    views
        .paste(&pty, "view", "a\x1bb\x03", before.revision)
        .unwrap();
    output(&pty, b"\x1b[?1l\x1b[?2004l");
    views.key(&pty, "view", "up", 0).unwrap();
    views.key(&pty, "view", "left", 5).unwrap();
    let next = views.snapshot(&pty, "view").unwrap();
    assert!(views.paste(&pty, "view", "stale", before.revision).is_err());
    views.paste(&pty, "view", "normal", next.revision).unwrap();
    for expected in [
        "\x1bOA",
        "\x1b[200~ab\x1b[201~",
        "\x1b[A",
        "\x1b[1;6D",
        "normal",
    ] {
        assert_eq!(
            capture.recv_timeout(Duration::from_secs(1)).unwrap(),
            expected.as_bytes()
        );
    }
    views.remove("view");
    output(&pty, b"\x1b[5n");
    assert_eq!(
        capture.recv_timeout(Duration::from_secs(1)).unwrap(),
        b"\x1b[0n"
    );
    stop(&pty);
}

#[test]
fn views_deliver_input_to_the_child_and_bound_subscriptions() {
    let pty = child();
    let views = Views::new(&pty);
    let frame = views.snapshot(&pty, "v").unwrap();
    views.key(&pty, "v", "a", 0).unwrap();
    views.paste(&pty, "v", "bc", frame.revision).unwrap();
    views.key(&pty, "v", "enter", 0).unwrap();
    wait_for(&pty, "DONE_abc!");
    for n in 1..MAX_VIEWS {
        views.scroll(&pty, &n.to_string(), 1).unwrap();
    }
    assert_eq!(
        views.snapshot(&pty, "overflow").unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    views.remove("v");
    views.snapshot(&pty, "overflow").unwrap();
    stop(&pty);
}

#[test]
fn raw_pixels_are_visible_only_in_their_published_projection() {
    let pty = child();
    let views = Views::new(&pty);
    output(
        &pty,
        b"\x1b[Ha\x1b_Ga=T,f=32,s=1,v=1,i=4,p=1,q=2,C=1;AQID/w==\x1b\\",
    );
    let first = views.snapshot(&pty, "a").unwrap();
    let image = first.images.first().expect("one placement");
    assert_eq!(image.byte_len, 4);
    let pixels = views
        .image(&pty, "a", first.revision, image.version)
        .unwrap();
    assert_eq!(pixels.as_slice(), &[1, 2, 3, 255]);
    assert!(
        views
            .image(&pty, "b", first.revision, image.version)
            .is_err()
    );
    for n in 2..=132 {
        output(
            &pty,
            format!("\x1b_Ga=p,i=4,p={n},q=2,C=1\x1b\\").as_bytes(),
        );
    }
    let next = views.snapshot(&pty, "a").unwrap();
    assert_eq!(next.images.len(), 128);
    assert!(next.images_truncated);
    assert!(
        views
            .image(&pty, "a", first.revision, image.version)
            .is_err()
    );
    assert!(Arc::ptr_eq(
        &pixels,
        &views
            .image(&pty, "a", next.revision, image.version)
            .unwrap()
    ));
    assert!(!serde_json::to_string(&next).unwrap().contains("AQID/w=="));
    views.scroll(&pty, "a", 0).unwrap();
    assert!(
        views
            .image(&pty, "a", next.revision, image.version)
            .is_err()
    );
    // Keeping a raw media lease must not hold Term or block input and stop.
    input(&pty, "active");
    stop(&pty);
    assert_eq!(pixels.as_slice(), &[1, 2, 3, 255]);
}

#[test]
fn wheel_survives_only_repaints_in_the_same_view_and_mouse_epoch() {
    use loom_api::{MouseGesture, MouseInput};
    let pty = child();
    let views = Views::new(&pty);
    output(&pty, b"\x1b[?1049h\x1b[?1007h");
    let rev = |id| views.snapshot(&pty, id).unwrap().revision;
    let first = rev("a");
    let other = rev("b");
    let capture = pty.capture_input();
    let send = |revision| {
        views
            .submit_mouse(
                &pty,
                "a",
                MouseInput {
                    revision,
                    column: 0,
                    row: 0,
                    modifiers: 0,
                    gesture: MouseGesture::Wheel {
                        steps: 1,
                        alternate: true,
                    },
                },
                Arc::new(|| Ok(())),
            )
            .unwrap()
            .is_some()
    };
    for _ in 0..6 {
        output(&pty, b"\rworking");
        rev("a");
    }
    assert!(send(first));
    assert_eq!(
        capture.recv_timeout(Duration::from_secs(1)).unwrap(),
        b"\x1b[A"
    );
    assert!(!send(0) && !send(other));
    for _ in 0..16 {
        rev("a");
    }
    assert!(!send(first));
    let old = rev("a");
    pty.with_metadata(|m| m.mouse_epoch.fetch_add(1, Ordering::Release));
    assert!(!send(old));
    let fresh = rev("a");
    assert!(!send(old));
    views.scroll(&pty, "a", 0).unwrap();
    assert!(!send(fresh));
    assert!(capture.try_recv().is_err());
    stop(&pty);
}

#[test]
fn alternate_wheel_never_leaks_after_exit() {
    use loom_api::{MouseGesture::Wheel, MouseInput};
    let pty = child();
    let views = Views::new(&pty);
    output(&pty, b"\x1b[?1049h\x1b[?1007h\x1b[?1l");
    let revision = views.snapshot(&pty, "v").unwrap().revision;
    let capture = pty.capture_input();
    let send = |steps, column, alternate| {
        views
            .submit_mouse(
                &pty,
                "v",
                MouseInput {
                    column,
                    row: 0,
                    revision,
                    gesture: Wheel { steps, alternate },
                    modifiers: 0,
                },
                Arc::new(|| Ok(())),
            )
            .unwrap()
            .is_some()
    };

    assert!(!send(1, 0, false));
    assert!(!send(1, 64, true));
    assert!(!send(10000, 0, true));
    for (mode, expected) in [
        (b"\x1b[?1l", b"\x1b[A\x1b[A"),
        (b"\x1b[?1h", b"\x1bOA\x1bOA"),
    ] {
        output(&pty, mode);
        assert!(send(2, 0, true));
        assert_eq!(
            capture.recv_timeout(Duration::from_secs(1)).unwrap(),
            expected
        );
        assert!(send(-1, 0, true));
        assert_eq!(
            capture.recv_timeout(Duration::from_secs(1)).unwrap(),
            [27, expected[1], b'B']
        );
    }
    output(&pty, b"\x1b[?1049l");
    assert!(!send(1, 0, true));
    assert!(capture.try_recv().is_err());
    stop(&pty);
}
