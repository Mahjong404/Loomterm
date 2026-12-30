//! Viewport-local selection, double/triple click ranges, text extraction,
//! and URL detection for Ctrl+Click link opening.
use crate::WorkspaceView;
use ely_gpui_component::terminal::links;
use gpui::{ClipboardItem, Context};
use loom_api::ViewportSnapshot;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct CellPos {
    pub row: usize,
    pub col: usize,
}

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Selection {
    pub target: String,
    pub anchor: CellPos,
    pub head: CellPos,
    pub revision: u64,
    pub dims: (usize, usize),
    pub offset: usize,
    pub fingerprint: u64,
}

/// Computes a fast hash over the rows intersecting `anchor..=head` so benign
/// backend revision bumps (cursor/style/focus refreshes) do not wipe an intact selection.
pub(crate) fn rows_fingerprint(grid: &ViewportSnapshot, anchor: CellPos, head: CellPos) -> u64 {
    let (start, end) = if anchor <= head {
        (anchor, head)
    } else {
        (head, anchor)
    };
    let mut hasher = DefaultHasher::new();
    for row in start.row..=end.row {
        if let Some(line) = grid.rows.get(row) {
            line.hash(&mut hasher);
        }
        row.hash(&mut hasher);
    }
    hasher.finish()
}

impl Selection {
    pub fn ordered(&self) -> (CellPos, CellPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn col_range_for_row(&self, row: usize, cols: usize) -> Option<(usize, usize)> {
        let (start, end) = self.ordered();
        if row < start.row || row > end.row {
            return None;
        }
        let s = if row == start.row { start.col } else { 0 };
        let e = if row == end.row { end.col } else { cols };
        (e > s).then_some((s, e))
    }
}

pub(crate) fn selection_valid_for(sel: &Selection, target: &str, grid: &ViewportSnapshot) -> bool {
    sel.target == target
        && !sel.is_empty()
        && sel.dims == (grid.columns, grid.lines)
        && sel.offset == grid.offset
        && (sel.revision == grid.revision
            || sel.fingerprint == rows_fingerprint(grid, sel.anchor, sel.head))
}

/// Checks whether a selection may remain stored across `prepaint`.
/// While a left-button drag is active, the initial `anchor == head` frame must survive
/// so subsequent mouse-move events can expand the range instead of aborting the drag.
pub(crate) fn selection_alive_for(
    sel: &Selection,
    target: &str,
    grid: &ViewportSnapshot,
    dragging: bool,
) -> bool {
    if !dragging {
        return selection_valid_for(sel, target, grid);
    }
    sel.target == target
        && sel.dims == (grid.columns, grid.lines)
        && sel.offset == grid.offset
        && (sel.revision == grid.revision
            || sel.fingerprint == rows_fingerprint(grid, sel.anchor, sel.head))
}

pub(crate) enum SelectionStatus {
    None,
    Valid(Selection),
    Stale,
}

pub(crate) fn extract_text(grid: &ViewportSnapshot, sel: &Selection) -> String {
    let (start, end) = sel.ordered();
    let mut lines: Vec<String> = Vec::new();
    for (row, line) in grid.rows.iter().enumerate() {
        if row < start.row || row > end.row {
            continue;
        }
        let s_col = if row == start.row { start.col } else { 0 };
        let e_col = if row == end.row { end.col } else { usize::MAX };
        let mut piece = String::new();
        let mut col = 0usize;
        for grapheme in line.graphemes(true) {
            let w = grapheme.width();
            let g_end = col + w;
            if g_end > s_col && col < e_col {
                piece.push_str(grapheme);
            }
            col = g_end;
            if col >= e_col {
                break;
            }
        }
        // Trim only padding spaces on full-width trailing selections, preserving blank lines.
        if e_col == usize::MAX || e_col >= grid.columns {
            lines.push(piece.trim_end_matches(' ').to_owned());
        } else {
            lines.push(piece);
        }
    }
    lines.join("\n")
}

pub(crate) fn word_bounds_at(line: &str, col: usize) -> (usize, usize) {
    let is_word = |g: &str| {
        g.chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '~'))
    };
    let mut tokens: Vec<(usize, usize, bool)> = Vec::new();
    let mut cur = 0usize;
    for g in line.graphemes(true) {
        let w = g.width().max(1);
        tokens.push((cur, cur + w, is_word(g)));
        cur += w;
    }
    let Some(idx) = tokens.iter().position(|(s, e, _)| col >= *s && col < *e) else {
        return (col, col.saturating_add(1));
    };
    let kind = tokens[idx].2;
    let mut left = idx;
    while left > 0 && tokens[left - 1].2 == kind {
        left -= 1;
    }
    let mut right = idx;
    while right + 1 < tokens.len() && tokens[right + 1].2 == kind {
        right += 1;
    }
    (tokens[left].0, tokens[right].1)
}

/// Only explicit `http://` / `https://` URLs are allowed for direct OS launch.
pub(crate) fn url_at(line: &str, col: usize) -> Option<(usize, usize, String)> {
    let found = links(line);
    for (span, _target) in found {
        let Some(slice) = line.get(span.start..span.end) else {
            continue;
        };
        let lower = slice.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            continue;
        }
        let start_col = line[..span.start].width();
        let end_col = start_col + slice.width();
        if col >= start_col && col < end_col {
            return Some((start_col, end_col, slice.to_owned()));
        }
    }
    None
}

impl WorkspaceView {
    pub(crate) fn selection_status_for(&self, target: &str) -> SelectionStatus {
        let Some(sel) = self.ime.selection.as_ref() else {
            return SelectionStatus::None;
        };
        if sel.target != target || sel.is_empty() {
            return SelectionStatus::None;
        }
        let Some(frame) = self.data.frames.get(target) else {
            return SelectionStatus::Stale;
        };
        if selection_valid_for(sel, target, &frame.grid) {
            SelectionStatus::Valid(sel.clone())
        } else {
            SelectionStatus::Stale
        }
    }

    fn valid_selection(&self) -> Option<Selection> {
        let target = self.active_target()?;
        match self.selection_status_for(&target) {
            SelectionStatus::Valid(sel) => Some(sel),
            SelectionStatus::Stale | SelectionStatus::None => None,
        }
    }

    pub(crate) fn consume_stale_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.active_target() else {
            return self.ime.selection.take().is_some();
        };
        if matches!(self.selection_status_for(&target), SelectionStatus::Stale) {
            self.ime.selection = None;
            self.ime.dragging_selection = false;
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn has_active_selection(&self) -> bool {
        self.valid_selection().is_some()
    }

    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.ime.dragging_selection = false;
        if self.ime.selection.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn copy_active_selection(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.valid_selection() else {
            self.ime.selection = None;
            self.ime.dragging_selection = false;
            return;
        };
        let Some(frame) = self.data.frames.get(&sel.target) else {
            return;
        };
        let text = extract_text(&frame.grid, &sel);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(crate) fn copy_selection_for(&mut self, target: &str, cx: &mut Context<Self>) {
        let sel = match self.selection_status_for(target) {
            SelectionStatus::Valid(sel) => sel,
            SelectionStatus::Stale => {
                self.ime.selection = None;
                self.ime.dragging_selection = false;
                return;
            }
            SelectionStatus::None => return,
        };
        let Some(frame) = self.data.frames.get(target) else {
            return;
        };
        let text = extract_text(&frame.grid, &sel);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(crate) fn select_all_for(&mut self, target: &str, cx: &mut Context<Self>) {
        let Some(frame) = self.data.frames.get(target) else {
            return;
        };
        let last_row = frame.grid.rows.len().saturating_sub(1);
        let anchor = CellPos { row: 0, col: 0 };
        let head = CellPos {
            row: last_row,
            col: frame.grid.columns,
        };
        self.ime.selection = Some(Selection {
            target: frame.target.clone(),
            anchor,
            head,
            revision: frame.grid.revision,
            dims: (frame.grid.columns, frame.grid.lines),
            offset: frame.grid.offset,
            fingerprint: rows_fingerprint(&frame.grid, anchor, head),
        });
        cx.notify();
    }

    pub(crate) fn select_all_visible(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.active_target() {
            self.select_all_for(&target, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_extracts_ascii_and_cjk_lines() {
        let grid = ViewportSnapshot {
            rows: vec!["hello 世界!".into(), "second row".into()],
            columns: 20,
            lines: 2,
            ..Default::default()
        };
        let anchor = CellPos { row: 0, col: 6 };
        let head = CellPos { row: 1, col: 6 };
        let sel = Selection {
            target: "t1".into(),
            anchor,
            head,
            revision: 0,
            dims: (20, 2),
            offset: 0,
            fingerprint: rows_fingerprint(&grid, anchor, head),
        };
        assert_eq!(extract_text(&grid, &sel), "世界!\nsecond");
    }

    #[test]
    fn word_bounds_and_url_detection_work() {
        let line = "see https://github.com/Mahjong404/Loomterm now";
        let (s, e) = word_bounds_at("foo bar_baz qux", 6);
        assert_eq!((s, e), (4, 11));
        let url = url_at(line, 10).unwrap();
        assert_eq!(url.2, "https://github.com/Mahjong404/Loomterm");
        assert!(url_at("open file:///C:/Windows/System32/cmd.exe", 8).is_none());
    }

    #[test]
    fn extract_text_preserves_leading_blank_lines_and_trailing_spaces_in_partial_col() {
        let grid = ViewportSnapshot {
            rows: vec!["".into(), "  abc  ".into(), "".into(), "end".into()],
            columns: 10,
            lines: 4,
            revision: 7,
            ..Default::default()
        };
        let anchor = CellPos { row: 0, col: 0 };
        let head = CellPos { row: 3, col: 3 };
        let sel = Selection {
            target: "t1".into(),
            anchor,
            head,
            revision: 7,
            dims: (10, 4),
            offset: 0,
            fingerprint: rows_fingerprint(&grid, anchor, head),
        };
        assert_eq!(extract_text(&grid, &sel), "\n  abc\n\nend");
        assert!(selection_valid_for(&sel, "t1", &grid));
        // Benign revision bump with identical selected row text keeps selection alive.
        let mut bumped = grid.clone();
        bumped.revision = 8;
        assert!(selection_valid_for(&sel, "t1", &bumped));
        // Content rewrite on a selected row invalidates the selection.
        let mut rewritten = grid.clone();
        rewritten.revision = 9;
        rewritten.rows[1] = "  xyz  ".into();
        assert!(!selection_valid_for(&sel, "t1", &rewritten));
        // Offset or dimension change invalidates the selection.
        let mut scrolled = grid.clone();
        scrolled.offset = 1;
        assert!(!selection_valid_for(&sel, "t1", &scrolled));
        let mut resized = grid;
        resized.columns = 12;
        assert!(!selection_valid_for(&sel, "t1", &resized));
    }

    #[test]
    fn empty_selection_survives_prepaint_only_while_dragging() {
        let grid = ViewportSnapshot {
            rows: vec!["hello world".into()],
            columns: 20,
            lines: 1,
            revision: 3,
            ..Default::default()
        };
        let pos = CellPos { row: 0, col: 2 };
        let empty = Selection {
            target: "t1".into(),
            anchor: pos,
            head: pos,
            revision: 3,
            dims: (20, 1),
            offset: 0,
            fingerprint: rows_fingerprint(&grid, pos, pos),
        };
        assert!(!selection_valid_for(&empty, "t1", &grid));
        assert!(!selection_alive_for(&empty, "t1", &grid, false));
        assert!(selection_alive_for(&empty, "t1", &grid, true));
        // Geometry or content change still invalidates even while dragging.
        let mut scrolled = grid.clone();
        scrolled.offset = 2;
        assert!(!selection_alive_for(&empty, "t1", &scrolled, true));
        let mut rewritten = grid;
        rewritten.revision = 4;
        rewritten.rows[0] = "changed row".into();
        assert!(!selection_alive_for(&empty, "t1", &rewritten, true));
    }
}
