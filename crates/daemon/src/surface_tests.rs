use alacritty_terminal::{
    event::VoidListener,
    grid::Scroll,
    term::{Config, test::TermSize},
    vte::ansi::Processor,
};

use super::*;

fn terminal(columns: usize, lines: usize) -> Term<VoidListener> {
    Term::new(
        Config::default(),
        &TermSize::new(columns, lines),
        VoidListener,
    )
}

#[test]
fn projection_preserves_cells_and_cursor() {
    let mut term = terminal(12, 3);
    let mut parser: Processor = Processor::new();
    parser.advance(
        &mut term,
        "\x1b]10;#123456\x07\x1b]8;id=url;https://example.org\x07\x1b[1;4:3;58;2;1;2;3m中e\u{301}\x1b]8;;\x07".as_bytes(),
    );
    let snapshot = Surface::capture(&term, 1).unwrap();
    let cells: Vec<_> = snapshot
        .cells()
        .iter()
        .map(SurfaceCell::to_cell)
        .collect::<Result<_, _>>()
        .unwrap();
    let expected = term
        .renderable_content()
        .display_iter
        .map(|entry| entry.cell);
    assert!(
        cells
            .iter()
            .zip(expected)
            .all(|(actual, expected)| actual == expected)
    );
    assert!(cells[0].flags.contains(Flags::WIDE_CHAR));
    assert!(cells[1].flags.contains(Flags::WIDE_CHAR_SPACER));
    assert_eq!(cells[2].zerowidth(), Some(&['\u{301}'][..]));
    assert_eq!(
        snapshot.header.cursor.point,
        term.renderable_content().cursor.point.into()
    );
    assert_eq!(
        snapshot.header.colors().unwrap()[NamedColor::Foreground],
        term.colors()[NamedColor::Foreground]
    );
}

#[test]
fn pages_reconstruct_large_captures_under_the_control_frame_bound() {
    let mut term = terminal(256, 24);
    let mut parser: Processor = Processor::new();
    let cell = "\x1b[38;2;11;22;33;48;2;44;55;66m中e\u{301}";
    parser.advance(&mut term, cell.repeat(1500).as_bytes());
    let snapshot = Surface::capture(&term, 12).unwrap();
    let mut offset = 0;
    let mut fetched = Vec::new();
    loop {
        let chunk = snapshot.chunk(offset).unwrap();
        assert_eq!(chunk.revision, 12);
        assert_eq!(chunk.start, offset);
        let wire = serde_json::to_vec(&chunk).unwrap();
        assert!(wire.len() < 64 * 1024);
        let chunk: SurfaceChunk = serde_json::from_slice(&wire).unwrap();
        fetched.extend(chunk.cells);
        let Some(next) = chunk.next else {
            break;
        };
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(fetched, snapshot.cells());
    assert!(snapshot.chunk(snapshot.cells().len() + 1).is_err());
    assert!(cell_count(usize::MAX, 1).is_err());
    assert!(cell_count(MAX_COLUMNS, MAX_LINES).is_err());
}

#[test]
fn rows_merge_to_the_direct_projection_before_full_fallback() {
    let mut term = terminal(12, 3);
    let mut parser: Processor = Processor::new();
    parser.advance(&mut term, b"zero\r\none\r\ntwo\r\nthree");
    let base = Surface::capture(&term, 21).unwrap();
    parser.advance(&mut term, b"\x1b[2;4HX");
    let next = Surface::capture(&term, 22).unwrap();
    let delta = next.delta(&base).unwrap();
    assert_eq!(delta.base_revision, 21);
    assert_eq!(delta.header.revision, 22);
    assert_eq!(delta.rows, [1]);
    let mut cells = base.cells().to_vec();
    for row in delta.rows {
        let chunk = next.row_chunk(row, 0).unwrap();
        assert!(chunk.next.is_none());
        cells[chunk.start..chunk.start + chunk.cells.len()].clone_from_slice(&chunk.cells);
    }
    assert_eq!(cells, next.cells());
    assert!(next.delta(&next).is_none());

    term.scroll_display(Scroll::Delta(1));
    let scrolled = Surface::capture(&term, 23).unwrap();
    assert_eq!(scrolled.header.display_offset, 1);
    assert!(scrolled.delta(&next).is_none());
    parser.advance(&mut term, b"\x1b[?1049h");
    let alternate = Surface::capture(&term, 24).unwrap();
    assert!(alternate.delta(&next).is_none());
    term.resize(TermSize::new(20, 4));
    let resized = Surface::capture(&term, 25).unwrap();
    assert!(resized.delta(&alternate).is_none());
}

#[test]
fn malformed_headers_and_cells_fail_before_rendering() {
    let mut snapshot = Surface::capture(&terminal(2, 2), 1).unwrap();
    let header = &snapshot.header;
    assert!(header.decode_cells(&snapshot.cells()[1..]).is_err());
    let mut invalid = header.clone();
    invalid.history_size = i32::MAX as usize;
    assert!(invalid.viewport_cell_count().is_err());
    invalid = header.clone();
    invalid.display_offset = 1;
    assert!(invalid.viewport_cell_count().is_err());
    invalid = header.clone();
    invalid.cursor.point.column = header.columns;
    assert!(invalid.viewport_cell_count().is_err());
    invalid = header.clone();
    invalid.color_overrides.extend([(0, [0; 3]), (0, [1; 3])]);
    assert!(invalid.colors().is_err());

    let mut oversized = snapshot.cells()[0].clone();
    oversized.combining = vec!['\u{301}'; MAX_CELL_EXTRA / size_of::<char>() + 1];
    assert!(oversized.to_cell().is_err());

    snapshot.header.columns = usize::MAX;
    assert!(snapshot.row_chunk(1, 0).is_err());
}
