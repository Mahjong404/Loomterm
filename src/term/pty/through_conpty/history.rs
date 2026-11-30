use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Column, Line},
};

use super::{console_probe::Console, *};

#[test]
fn windows_headless_history_maintenance() {
    lifecycle::isolated(
        "term::pty::through_conpty::history::windows_headless_history_maintenance",
        check_history,
    );
}

pub(super) fn child(console: &mut Console) -> i32 {
    let mut output = String::new();
    for row in 0..320 {
        use std::fmt::Write;
        write!(output, "\x1b[31mrow {row:03} 中🙂e\u{301}\x1b[0m\r\n").unwrap();
    }
    console.send(&output);
    console.next();
    console.send("\x1b[c");
    assert_eq!(console.read_until(b"c"), "\x1b[?6c");
    17
}

fn check_history() {
    let (pty, _events) =
        console_probe::start("history", (80, 20), (8, 16), TerminalPalette::default());
    let (other, events) =
        console_probe::start("history", (80, 20), (8, 16), TerminalPalette::default());
    drop(events);
    let line = Line(-100);
    for runtime in [&pty, &other] {
        wait_until(|| {
            let term = runtime.term.lock();
            term.grid().history_size() >= 280 && term.grid().history_row_is_compact(line)
        });
    }

    let before = {
        let mut term = pty.term.lock();
        let row = term.grid()[line].clone();
        assert_eq!(row[Column(8)].c, '中');
        assert_eq!(row[Column(10)].c, '🙂');
        assert_eq!(row[Column(12)].zerowidth().unwrap(), ['\u{301}']);
        assert!(!term.grid().history_row_is_compact(line));
        term.scroll_display(Scroll::Delta(100));
        row
    };
    assert!(other.term.lock().grid().history_row_is_compact(line));
    pty.term.lock().scroll_display(Scroll::Bottom);
    wait_until(|| pty.term.lock().grid().history_row_is_compact(line));
    assert_eq!(pty.term.lock().grid()[line], before);

    pty.write(&b"g"[..]);
    assert!(matches!(
        pty.wait_for_shutdown(Duration::from_secs(12)),
        Some(ShutdownOutcome::Exited(Some(status))) if status.code() == Some(17)
    ));
    other.stop();
    assert_eq!(
        other.wait_for_shutdown(Duration::from_secs(12)),
        Some(ShutdownOutcome::Stopped)
    );
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "headless history did not compact"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
