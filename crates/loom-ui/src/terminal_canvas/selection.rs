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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Selection {
    pub target: String,
    pub anchor: CellPos,
    pub head: CellPos,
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

pub(crate) fn extract_text(grid: &ViewportSnapshot, sel: &Selection) -> String {
    let (start, end) = sel.ordered();
    let mut out = String::new();
    for (row, line) in grid.rows.iter().enumerate() {
        if row < start.row || row > end.row {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        let s_col = if row == start.row { start.col } else { 0 };
        let e_col = if row == end.row { end.col } else { usize::MAX };
        let mut col = 0usize;
        for grapheme in line.graphemes(true) {
            let w = grapheme.width();
            let g_end = col + w;
            if g_end > s_col && col < e_col {
                out.push_str(grapheme);
            }
            col = g_end;
            if col >= e_col {
                break;
            }
        }
    }
    out.trim_end_matches(' ').to_owned()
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

pub(crate) fn url_at(line: &str, col: usize) -> Option<(usize, usize, String)> {
    let found = links(line);
    for (span, _target) in found {
        let Some(slice) = line.get(span.start..span.end) else {
            continue;
        };
        let start_col = line[..span.start].width();
        let end_col = start_col + slice.width();
        if col >= start_col && col < end_col {
            return Some((start_col, end_col, slice.to_owned()));
        }
    }
    None
}

impl WorkspaceView {
    pub(crate) fn has_active_selection(&self) -> bool {
        let Some(target) = self.active_target() else {
            return false;
        };
        self.ime
            .selection
            .as_ref()
            .is_some_and(|s| s.target == target && !s.is_empty())
    }

    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.ime.selection.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn copy_active_selection(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.ime.selection.clone() else {
            return;
        };
        if sel.is_empty() {
            return;
        }
        let Some(frame) = self.data.frames.get(&sel.target) else {
            return;
        };
        let text = extract_text(&frame.grid, &sel);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(crate) fn select_all_visible(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.active_frame() else {
            return;
        };
        let last_row = frame.grid.rows.len().saturating_sub(1);
        self.ime.selection = Some(Selection {
            target: frame.target.clone(),
            anchor: CellPos { row: 0, col: 0 },
            head: CellPos {
                row: last_row,
                col: frame.grid.columns,
            },
        });
        cx.notify();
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
        let sel = Selection {
            target: "t1".into(),
            anchor: CellPos { row: 0, col: 6 },
            head: CellPos { row: 1, col: 6 },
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
    }
}
