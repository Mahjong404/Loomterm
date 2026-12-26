use gpui::{
    Bounds, Font, IntoElement, Styled, TextAlign, TextRun, canvas, fill, point, px, rgb, size,
};
use std::sync::mpsc;

const CELL_WIDTH: f32 = 8.4;
const CELL_HEIGHT: f32 = 18.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GridExtent {
    pub columns: u16,
    pub rows: u16,
}

impl GridExtent {
    pub const fn cell_count(self) -> usize {
        self.columns as usize * self.rows as usize
    }

    pub const fn is_valid(self) -> bool {
        self.columns > 0 && self.rows > 0
    }
}

pub fn grid_extent(width: f32, height: f32) -> GridExtent {
    GridExtent {
        columns: (width.max(0.0) / CELL_WIDTH)
            .floor()
            .clamp(1.0, u16::MAX as f32) as u16,
        rows: (height.max(0.0) / CELL_HEIGHT)
            .floor()
            .clamp(1.0, u16::MAX as f32) as u16,
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TerminalGrid {
    pub rows: Vec<String>,
    pub cursor: Option<(usize, usize)>,
    pub columns: usize,
    pub lines: usize,
}

impl TerminalGrid {
    pub fn visible_rows(
        &self,
        extent: GridExtent,
        scroll_anchor: usize,
    ) -> impl Iterator<Item = &str> {
        self.rows
            .iter()
            .skip(scroll_anchor)
            .take(extent.rows as usize)
            .map(String::as_str)
    }

    pub fn cursor_visible(
        &self,
        extent: GridExtent,
        scroll_anchor: usize,
    ) -> Option<(usize, usize)> {
        self.cursor.and_then(|(row, column)| {
            (row >= scroll_anchor && row < scroll_anchor + extent.rows as usize)
                .then_some((row - scroll_anchor, column))
        })
    }
}

#[derive(Clone, Debug)]
pub enum TerminalInput {
    Key { key: String, modifiers: u8 },
    Resize(GridExtent),
}

pub fn terminal_canvas(
    grid: TerminalGrid,
    background: u32,
    foreground: u32,
    input: Option<mpsc::Sender<TerminalInput>>,
) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            let extent = grid_extent(bounds.size.width.into(), bounds.size.height.into());
            if let Some(input) = &input {
                let _ = input.send(TerminalInput::Resize(extent));
            }
            extent
        },
        move |bounds, extent, window, cx| {
            window.paint_quad(fill(bounds, rgb(background)));
            let line_height = px(CELL_HEIGHT);
            let cell_width = px(CELL_WIDTH);
            let visible_rows = extent.rows as usize;
            for (index, row) in grid.rows.iter().take(visible_rows).enumerate() {
                if row.is_empty() {
                    continue;
                }
                let run = TextRun {
                    len: row.len(),
                    font: Font::default(),
                    color: rgb(foreground).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped =
                    window
                        .text_system()
                        .shape_line(row.clone().into(), px(13.0), &[run], None);
                let origin = bounds.origin + point(px(0.0), line_height * index as f32);
                let _ = shaped.paint(
                    origin,
                    line_height,
                    TextAlign::Left,
                    Some(bounds.size.width),
                    window,
                    cx,
                );
            }
            if let Some((row, column)) = grid.cursor
                && row < visible_rows
                && column < extent.columns as usize
            {
                let origin =
                    bounds.origin + point(cell_width * column as f32, line_height * row as f32);
                window.paint_quad(fill(
                    Bounds::new(origin, size(px(1.5), line_height)),
                    rgb(foreground),
                ));
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extent_uses_whole_cells_and_never_reports_zero() {
        assert_eq!(
            grid_extent(CELL_WIDTH * 80.9, CELL_HEIGHT * 24.1),
            GridExtent {
                columns: 80,
                rows: 24
            }
        );
        assert_eq!(
            grid_extent(0.0, 0.0),
            GridExtent {
                columns: 1,
                rows: 1
            }
        );
    }

    #[test]
    fn cursor_and_rows_follow_an_independent_scroll_anchor() {
        let grid = TerminalGrid {
            rows: vec!["zero".into(), "one".into(), "two".into()],
            cursor: Some((2, 4)),
            ..Default::default()
        };
        let extent = GridExtent {
            columns: 80,
            rows: 1,
        };
        assert_eq!(grid.visible_rows(extent, 1).collect::<Vec<_>>(), ["one"]);
        assert_eq!(grid.cursor_visible(extent, 1), None);
        assert_eq!(grid.cursor_visible(extent, 2), Some((0, 4)));
        assert_eq!(extent.cell_count(), 80);
    }
}
