use alacritty_terminal::{
    Term,
    event::VoidListener,
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, test::TermSize},
    vte::ansi::Processor,
};

type Terminal = Term<VoidListener>;

fn terminal(scrollback: usize) -> (Terminal, Processor) {
    let config = Config {
        scrolling_history: scrollback,
        ..Config::default()
    };
    (
        Term::new(config, &TermSize::new(40, 12), VoidListener),
        Processor::new(),
    )
}

fn write_rows(term: &mut Terminal, parser: &mut Processor, range: std::ops::Range<usize>) {
    for row in range {
        let line = format!(
            "\x1b[31mrow {row:04} 中🙂e\u{301}\x1b[0m \x1b]8;id=fixture;https://example.test\x1b\\link\x1b]8;;\x1b\\\r\n"
        );
        parser.advance(term, line.as_bytes());
    }
}

fn compact(term: &mut Terminal) -> usize {
    let mut total = 0;
    loop {
        let (examined, changed) = term.compact_history_batch(31);
        assert!(changed <= examined && examined <= 31);
        total += changed;
        if examined == 0 {
            return total;
        }
    }
}

fn rows(
    term: &Terminal,
) -> Vec<alacritty_terminal::grid::Row<alacritty_terminal::term::cell::Cell>> {
    (term.topmost_line().0..=term.bottommost_line().0)
        .map(|line| term.grid()[Line(line)].clone())
        .collect()
}

#[test]
fn history_batches_preserve_rows_and_only_revisit_unpacked_or_new_rows() {
    let (mut term, mut parser) = terminal(107);
    write_rows(&mut term, &mut parser, 0..240);
    let expected = rows(&term);
    assert_eq!(term.grid().history_size(), 107);
    assert_eq!(compact(&mut term), 95);
    assert_eq!(term.compact_history_batch(31), (0, 0));

    let oldest = term.topmost_line();
    let mut selection = Selection::new(
        SelectionType::Simple,
        Point::new(oldest, Column(0)),
        Side::Left,
    );
    selection.update(Point::new(oldest, Column(7)), Side::Right);
    term.selection = Some(selection);
    let selected = term.selection_to_string().unwrap();
    assert!(selected.starts_with("row "), "{selected:?}");
    assert_eq!(term.compact_history_batch(31), (1, 1));
    assert_eq!(term.compact_history_batch(31), (0, 0));

    write_rows(&mut term, &mut parser, 240..245);
    assert_eq!(term.compact_history_batch(31), (5, 5));
    assert_eq!(term.compact_history_batch(31), (0, 0));
    assert_eq!(
        rows(&term)[..expected.len() - 6],
        expected[5..expected.len() - 1]
    );
}

#[test]
fn history_batches_keep_viewport_reflow_alt_screen_and_capacity_semantics() {
    let (mut term, mut parser) = terminal(1300);
    let (mut reference, mut reference_parser) = terminal(1300);
    for (term, parser) in [
        (&mut term, &mut parser),
        (&mut reference, &mut reference_parser),
    ] {
        write_rows(term, parser, 0..1650);
    }
    // Move through both segments of a wrapped ring before changing its shape.
    assert!(compact(&mut term) > 1000);
    term.scroll_display(Scroll::Delta(100));
    reference.scroll_display(Scroll::Delta(100));
    let protected = Line(-101);
    let expected = reference.grid()[protected].clone();
    assert_eq!(term.grid()[protected], expected);
    assert_eq!(compact(&mut term), 0);
    assert!(!term.grid().history_row_is_compact(protected));
    term.scroll_display(Scroll::Bottom);
    reference.scroll_display(Scroll::Bottom);
    assert_eq!(compact(&mut term), 1);

    for (term, parser) in [
        (&mut term, &mut parser),
        (&mut reference, &mut reference_parser),
    ] {
        term.resize(TermSize::new(19, 16));
        term.resize(TermSize::new(43, 10));
        term.set_runtime_defaults(170, Config::default().default_cursor_style);
        parser.advance(term, b"\x1b[?1049hsecondary\r\n");
    }
    assert_eq!(term.grid().history_size(), 0);
    assert!(
        compact(&mut term) > 0,
        "the hidden primary grid is maintained"
    );
    for (term, parser) in [
        (&mut term, &mut parser),
        (&mut reference, &mut reference_parser),
    ] {
        parser.advance(term, b"\x1b[?1049l");
    }
    assert_eq!(rows(&term), rows(&reference));
    assert!(term.grid().history_size() <= 170);

    parser.advance(&mut term, b"\x1b[3J\x1bc");
    assert_eq!(term.grid().history_size(), 0);
    assert_eq!(term.compact_history_batch(31), (0, 0));
    write_rows(&mut term, &mut parser, 0..40);
    assert!(compact(&mut term) > 0);
}

#[cfg(unix)]
#[test]
fn unix_headless_history_maintenance() {
    use std::time::{Duration, Instant};

    use super::{Launch, RuntimeConfig, ShutdownOutcome, spawn};
    use crate::term::{TerminalPalette, drop::Quote};

    let script = r#"stty raw -echo min 0 time 100 || exit 1
i=0
while [ "$i" -lt 260 ]; do
    printf '\033[31mrow %03d 中🙂é\033[0m\r\n' "$i"
    i=$((i + 1))
done
[ "$(dd bs=1 count=1 2>/dev/null)" = g ] || exit 2
printf '\033[c'
[ "$(dd bs=1 count=5 2>/dev/null)" = "$(printf '\033[?6c')" ] || exit 3
exit 17"#;
    let launch = Launch {
        program: Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        reports: false,
        quote: Quote::Posix,
    };
    let (pty, events) = spawn(
        &launch,
        (80, 20),
        (8, 16),
        RuntimeConfig::default(),
        TerminalPalette::default(),
    )
    .expect("Unix PTY starts");
    drop(events);
    let line = Line(-100);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let term = pty.term.lock();
        if term.grid().history_size() > 220 && term.grid().history_row_is_compact(line) {
            let row = &term.grid()[line];
            assert_eq!(row[Column(8)].c, '中');
            assert_eq!(row[Column(10)].c, '🙂');
            assert_eq!(row[Column(12)].zerowidth().unwrap(), ['\u{301}']);
            break;
        }
        drop(term);
        assert!(
            Instant::now() < deadline,
            "Unix scrollback was not compacted"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    pty.write(&b"g"[..]);
    assert!(matches!(
        pty.wait_for_shutdown(Duration::from_secs(8)),
        Some(ShutdownOutcome::Exited(Some(status))) if status.code() == Some(17)
    ));
}
