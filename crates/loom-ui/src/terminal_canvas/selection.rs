//! Cross-screen selection with ELYTerminal-aligned edge auto-scroll coordinates,
//! double/triple click ranges, text extraction, and URL detection for Ctrl+Click.
use crate::WorkspaceView;
use ely_gpui_component::terminal::links;
use gpui::{ClipboardItem, Context};
use loom_api::ViewportSnapshot;
use std::{
    collections::{BTreeMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Matches ELYTerminal `src/term/pointer.rs`: scroll step interval while dragging past an edge.
pub(crate) const EDGE_SCROLL_INTERVAL: Duration = Duration::from_millis(40);
/// Caps cached scrolled rows per selection to bound memory use during huge selections.
const MAX_CACHE_ROWS: usize = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct CellPos {
    pub row: usize,
    pub col: usize,
}

/// Converts a viewport row index (`0` = top) into an offset-invariant coordinate
/// counting upward from the live bottom line (`0` = newest row at `offset == 0`).
pub(crate) fn row_to_from_bottom(row: usize, lines: usize, offset: usize) -> i64 {
    offset as i64 + (lines.saturating_sub(1).saturating_sub(row)) as i64
}

/// Converts a `from_bottom` coordinate back into the current viewport row, if visible.
pub(crate) fn from_bottom_to_row(fb: i64, lines: usize, offset: usize) -> Option<usize> {
    if lines == 0 {
        return None;
    }
    let rel = fb - offset as i64;
    if rel < 0 || rel >= lines as i64 {
        return None;
    }
    Some((lines - 1) - rel as usize)
}

/// Exact ELYTerminal `overflow()` formula for edge auto-scrolling during drag selection.
/// Returns positive lines to scroll UP into history, negative to scroll DOWN toward tail,
/// clamped to one viewport height per tick so row caching never skips an entire screen.
pub(crate) fn edge_scroll_overflow(y_px: f32, cell_h: f32, lines: usize) -> i32 {
    if cell_h <= 0.0 || lines == 0 {
        return 0;
    }
    let bottom = cell_h * lines as f32;
    let cap = lines as i32;
    if y_px < 0.0 {
        (1 + (-y_px / cell_h) as i32).min(cap)
    } else if y_px >= bottom {
        (-1 - ((y_px - bottom) / cell_h) as i32).max(-cap)
    } else {
        0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Selection {
    pub target: String,
    pub anchor: CellPos,
    pub head: CellPos,
    pub anchor_fb: i64,
    pub head_fb: i64,
    pub revision: u64,
    pub dims: (usize, usize),
    pub offset: usize,
    pub fingerprint: u64,
    /// Rows captured while scrolling across viewports so off-screen lines remain copyable.
    pub row_cache: BTreeMap<i64, String>,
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
    pub(crate) fn new(
        target: String,
        anchor: CellPos,
        head: CellPos,
        grid: &ViewportSnapshot,
    ) -> Self {
        let mut sel = Self {
            target,
            anchor,
            head,
            anchor_fb: row_to_from_bottom(anchor.row, grid.lines, grid.offset),
            head_fb: row_to_from_bottom(head.row, grid.lines, grid.offset),
            revision: grid.revision,
            dims: (grid.columns, grid.lines),
            offset: grid.offset,
            fingerprint: rows_fingerprint(grid, anchor, head),
            row_cache: BTreeMap::new(),
        };
        sel.sync_row_cache(grid);
        sel
    }

    /// Returns `(start_fb, start_col, end_fb, end_col)` ordered top-to-bottom (`start_fb >= end_fb`).
    pub fn ordered_abs(&self) -> (i64, usize, i64, usize) {
        if self.anchor_fb > self.head_fb
            || (self.anchor_fb == self.head_fb && self.anchor.col <= self.head.col)
        {
            (self.anchor_fb, self.anchor.col, self.head_fb, self.head.col)
        } else {
            (self.head_fb, self.head.col, self.anchor_fb, self.anchor.col)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor_fb == self.head_fb && self.anchor.col == self.head.col
    }

    pub fn is_cross_screen(&self) -> bool {
        let (start_fb, _, end_fb, _) = self.ordered_abs();
        (start_fb - end_fb) >= self.dims.1 as i64
            || from_bottom_to_row(start_fb, self.dims.1, self.offset).is_none()
            || from_bottom_to_row(end_fb, self.dims.1, self.offset).is_none()
    }

    /// Updates the moving head endpoint from a cell in the given live viewport snapshot.
    pub(crate) fn update_head(&mut self, pos: CellPos, grid: &ViewportSnapshot) {
        self.head = pos;
        self.head_fb = row_to_from_bottom(pos.row, grid.lines, grid.offset);
        self.offset = grid.offset;
        self.revision = grid.revision;
        self.sync_row_cache(grid);
        if !self.is_cross_screen() {
            if let Some(a_row) = from_bottom_to_row(self.anchor_fb, grid.lines, grid.offset) {
                self.anchor.row = a_row;
            }
            self.fingerprint = rows_fingerprint(grid, self.anchor, self.head);
        }
    }

    /// Caches visible rows so starting-screen lines scrolled off during upward/downward
    /// drags are never lost before `head` sweeps over them (bounded by `MAX_CACHE_ROWS`).
    pub(crate) fn sync_row_cache(&mut self, grid: &ViewportSnapshot) {
        for (row, line) in grid.rows.iter().enumerate() {
            let fb = row_to_from_bottom(row, grid.lines, grid.offset);
            if self.row_cache.len() >= MAX_CACHE_ROWS && !self.row_cache.contains_key(&fb) {
                continue;
            }
            self.row_cache.insert(fb, line.clone());
        }
    }

    pub fn col_range_for_row(
        &self,
        row: usize,
        lines: usize,
        offset: usize,
        cols: usize,
    ) -> Option<(usize, usize)> {
        let fb = row_to_from_bottom(row, lines, offset);
        let (start_fb, start_col, end_fb, end_col) = self.ordered_abs();
        if fb > start_fb || fb < end_fb {
            return None;
        }
        let s = if fb == start_fb { start_col } else { 0 };
        let e = if fb == end_fb { end_col } else { cols };
        (e > s).then_some((s, e))
    }
}

pub(crate) fn selection_valid_for(sel: &Selection, target: &str, grid: &ViewportSnapshot) -> bool {
    if sel.target != target || sel.is_empty() || sel.dims != (grid.columns, grid.lines) {
        return false;
    }
    if sel.is_cross_screen() || sel.offset != grid.offset {
        // Cross-screen selections (or scrolled views after drag) stay valid while dims match.
        return true;
    }
    sel.revision == grid.revision || sel.fingerprint == rows_fingerprint(grid, sel.anchor, sel.head)
}

/// Checks whether a selection may remain stored across `prepaint`.
/// While a left-button drag is active, both `anchor == head` and scroll-offset
/// changes are valid so cross-screen auto-scroll dragging keeps running.
pub(crate) fn selection_alive_for(
    sel: &Selection,
    target: &str,
    grid: &ViewportSnapshot,
    dragging: bool,
) -> bool {
    if dragging {
        return sel.target == target && sel.dims == (grid.columns, grid.lines);
    }
    selection_valid_for(sel, target, grid)
}

pub(crate) enum SelectionStatus {
    None,
    Valid(Selection),
    Stale,
}

pub(crate) fn extract_text(grid: &ViewportSnapshot, sel: &Selection) -> String {
    let (start_fb, start_col, end_fb, end_col) = sel.ordered_abs();
    let mut lines: Vec<String> = Vec::new();
    for fb in (end_fb..=start_fb).rev() {
        let live_line =
            from_bottom_to_row(fb, grid.lines, grid.offset).and_then(|r| grid.rows.get(r));
        let line = live_line
            .or_else(|| sel.row_cache.get(&fb))
            .map_or("", String::as_str);
        let s_col = if fb == start_fb { start_col } else { 0 };
        let e_col = if fb == end_fb { end_col } else { usize::MAX };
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

impl super::ImeState {
    pub(super) fn refresh_selection(&mut self, target: &str, grid: &ViewportSnapshot) {
        let Some(sel) = self.selection.as_mut().filter(|s| s.target == target) else {
            return;
        };
        if selection_alive_for(sel, target, grid, self.dragging_selection) {
            sel.sync_row_cache(grid);
        } else {
            // Release the cached rows but keep the one-shot Ctrl+C guard.
            self.stale_selection = (!sel.is_empty()).then(|| sel.target.clone());
            self.selection = None;
            self.stop_drag_selection();
        }
    }

    fn take_stale(&mut self, target: &str) -> bool {
        self.stale_selection.take_if(|t| t == target).is_some()
    }

    pub(super) fn start_selection(
        &mut self,
        target: &str,
        grid: &ViewportSnapshot,
        pos: CellPos,
        clicks: usize,
        point: gpui::Point<gpui::Pixels>,
    ) {
        // All gestures finish on release. Only a single click tracks pointer movement.
        self.stale_selection = None;
        self.dragging_selection = true;
        self.drag_pos = (!matches!(clicks, 2 | 3)).then_some(point);
        let (start, end) = match clicks {
            2 => word_bounds_at(grid.rows.get(pos.row).map_or("", String::as_str), pos.col),
            3 => (0, grid.columns),
            _ => (pos.col, pos.col),
        };
        self.selection = Some(Selection::new(
            target.into(),
            CellPos { col: start, ..pos },
            CellPos { col: end, ..pos },
            grid,
        ));
    }

    pub(super) fn finish_selection(
        &mut self,
        enabled: bool,
        active: Option<(&str, &ViewportSnapshot)>,
    ) -> Option<String> {
        if !self.dragging_selection {
            return None;
        }
        self.stop_drag_selection();
        let sel = self.selection.as_ref()?;
        if sel.is_empty() {
            self.selection = None;
            return None;
        }
        let (target, grid) = active?;
        if !enabled || !selection_valid_for(sel, target, grid) {
            return None;
        }
        let text = extract_text(grid, sel);
        (text.width() > 0).then_some(text)
    }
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
        if self.ime.take_stale(&target)
            || matches!(self.selection_status_for(&target), SelectionStatus::Stale)
        {
            self.ime.selection = None;
            self.ime.dragging_selection = false;
            self.ime.drag_pos = None;
            self.ime.edge_scroll_task = None;
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn has_active_selection(&self) -> bool {
        self.valid_selection().is_some()
    }

    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.ime.stale_selection = None;
        self.ime.dragging_selection = false;
        self.ime.drag_pos = None;
        self.ime.edge_scroll_task = None;
        if self.ime.selection.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn copy_active_selection(&mut self, cx: &mut Context<Self>) {
        self.ime.stale_selection = None;
        let Some(sel) = self.valid_selection() else {
            self.ime.selection = None;
            self.ime.dragging_selection = false;
            self.ime.drag_pos = None;
            self.ime.edge_scroll_task = None;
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
                self.ime.drag_pos = None;
                self.ime.edge_scroll_task = None;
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
        self.ime.stale_selection = None;
        let Some(frame) = self.data.frames.get(target) else {
            return;
        };
        let last_row = frame.grid.rows.len().saturating_sub(1);
        let anchor = CellPos { row: 0, col: 0 };
        let head = CellPos {
            row: last_row,
            col: frame.grid.columns,
        };
        self.ime.selection = Some(Selection::new(
            frame.target.clone(),
            anchor,
            head,
            &frame.grid,
        ));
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
    fn prepaint_keeps_one_interrupt_guard_only_for_the_invalidated_target() {
        for resize in [true, false] {
            let mut grid = ViewportSnapshot {
                rows: vec!["alpha".into()],
                columns: 12,
                lines: 1,
                ..Default::default()
            };
            let mut ime = super::super::ImeState::default();
            let pos = CellPos { row: 0, col: 1 };
            ime.start_selection("t", &grid, pos, 2, Default::default());
            ime.finish_selection(false, Some(("t", &grid)));
            grid.revision += 1;
            if resize {
                grid.columns += 1;
            } else {
                grid.rows[0].clear();
            }
            ime.refresh_selection("t", &grid);
            ime.refresh_selection("t", &grid);
            assert!(ime.selection.is_none());
            assert!(!ime.take_stale("other"));
            assert!(ime.take_stale("t"));
            assert!(!ime.take_stale("t"));
        }
    }

    #[test]
    fn auto_copy_finishes_once_for_word_line_and_drag() {
        let grid = ViewportSnapshot {
            rows: vec!["alpha beta".into()],
            columns: 14,
            lines: 1,
            ..Default::default()
        };
        let mut ime = super::super::ImeState::default();
        for enabled in [false, true] {
            for (clicks, expected) in [(1, "pha"), (2, "alpha"), (3, "alpha beta")] {
                ime.start_selection(
                    "t",
                    &grid,
                    CellPos { row: 0, col: 2 },
                    clicks,
                    Default::default(),
                );
                if ime.drag_pos.is_some() {
                    ime.selection
                        .as_mut()
                        .unwrap()
                        .update_head(CellPos { row: 0, col: 5 }, &grid);
                }
                let mut finish = || ime.finish_selection(enabled, Some(("t", &grid)));
                assert_eq!(
                    finish().as_deref(),
                    enabled.then_some(expected),
                    "clicks={clicks}"
                );
                assert_eq!(finish(), None);
            }
        }
    }

    #[test]
    fn auto_copy_preserves_clipboard_on_empty_stale_and_missing_selection() {
        let mut ime = super::super::ImeState::default();
        let mut grid = ViewportSnapshot {
            rows: vec!["alpha".into()],
            columns: 14,
            lines: 1,
            ..Default::default()
        };
        let pos = CellPos { row: 0, col: 0 };
        for clicks in [1, 2, 3] {
            ime.start_selection("t", &grid, pos, clicks, Default::default());
            if clicks == 2 {
                grid.revision += 1;
                grid.rows[0].clear();
            }
            assert_eq!(ime.finish_selection(true, Some(("t", &grid))), None);
        }
        grid.rows[0] = "\u{200b}".into();
        ime.start_selection("t", &grid, pos, 3, Default::default());
        assert_eq!(ime.finish_selection(true, Some(("t", &grid))), None);
        ime.start_selection("t", &grid, pos, 3, Default::default());
        assert_eq!(ime.finish_selection(true, None), None);
    }

    #[test]
    fn selection_extracts_ascii_and_cjk_lines() {
        let grid = ViewportSnapshot {
            rows: vec!["hello 世界!".into(), "second row".into()],
            columns: 20,
            lines: 2,
            ..Default::default()
        };
        let sel = Selection::new(
            "t1".into(),
            CellPos { row: 0, col: 6 },
            CellPos { row: 1, col: 6 },
            &grid,
        );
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
        let sel = Selection::new(
            "t1".into(),
            CellPos { row: 0, col: 0 },
            CellPos { row: 3, col: 3 },
            &grid,
        );
        assert_eq!(extract_text(&grid, &sel), "\n  abc\n\nend");
        assert!(selection_valid_for(&sel, "t1", &grid));
        let mut bumped = grid.clone();
        bumped.revision = 8;
        assert!(selection_valid_for(&sel, "t1", &bumped));
        let mut rewritten = grid.clone();
        rewritten.revision = 9;
        rewritten.rows[1] = "  xyz  ".into();
        assert!(!selection_valid_for(&sel, "t1", &rewritten));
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
        let empty = Selection::new("t1".into(), pos, pos, &grid);
        assert!(!selection_valid_for(&empty, "t1", &grid));
        assert!(!selection_alive_for(&empty, "t1", &grid, false));
        assert!(selection_alive_for(&empty, "t1", &grid, true));
        let mut scrolled = grid.clone();
        scrolled.offset = 2;
        assert!(selection_alive_for(&empty, "t1", &scrolled, true));
        let mut resized = grid;
        resized.columns = 24;
        assert!(!selection_alive_for(&empty, "t1", &resized, true));
    }

    #[test]
    fn edge_scroll_overflow_matches_ely_formula() {
        assert_eq!(edge_scroll_overflow(10.0, 20.0, 10), 0);
        assert_eq!(edge_scroll_overflow(-1.0, 20.0, 10), 1);
        assert_eq!(edge_scroll_overflow(-40.0, 20.0, 10), 3);
        assert_eq!(edge_scroll_overflow(-999.0, 20.0, 10), 10);
        assert_eq!(edge_scroll_overflow(200.0, 20.0, 10), -1);
        assert_eq!(edge_scroll_overflow(240.0, 20.0, 10), -3);
        assert_eq!(edge_scroll_overflow(999.0, 20.0, 10), -10);
    }

    #[test]
    fn cross_screen_selection_extracts_cached_and_live_rows() {
        let bottom = ViewportSnapshot {
            rows: vec!["line 3".into(), "line 4".into()],
            columns: 20,
            lines: 2,
            offset: 0,
            revision: 1,
            ..Default::default()
        };
        let mut sel = Selection::new(
            "t1".into(),
            CellPos { row: 1, col: 6 },
            CellPos { row: 1, col: 6 },
            &bottom,
        );
        let top = ViewportSnapshot {
            rows: vec!["line 1".into(), "line 2".into()],
            columns: 20,
            lines: 2,
            offset: 2,
            revision: 2,
            ..Default::default()
        };
        sel.update_head(CellPos { row: 0, col: 0 }, &top);
        let mut ime = super::super::ImeState {
            selection: Some(sel.clone()),
            dragging_selection: true,
            ..Default::default()
        };
        assert_eq!(
            ime.finish_selection(true, Some(("t1", &top))).unwrap(),
            "line 1\nline 2\nline 3\nline 4"
        );
        assert!(sel.is_cross_screen());
        assert_eq!(extract_text(&top, &sel), "line 1\nline 2\nline 3\nline 4");
    }
}
