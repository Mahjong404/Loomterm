//! Terminal style runs use UTF-8 byte offsets. Resolve display columns before
//! shaping so fallback fonts cannot move subsequent cells.
use super::{Metrics, ThemeTokens, pictures, position};
use gpui::{Bounds, Pixels, Point, TextRun, Window, fill, point, px, rgb, size};
use loom_api::{Style, ViewportSnapshot};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn palette(index: u32) -> u32 {
    const BASIC: [u32; 16] = [
        0x17171d, 0xc54451, 0x28a16b, 0xcd9c35, 0x4575c3, 0x9a5dbc, 0x2b95a7, 0xc5c8d2, 0x6b707e,
        0xf16d75, 0x75ca93, 0xf0c874, 0x87b2f0, 0xc497ea, 0x77d6dd, 0xf7f8fe,
    ];
    match index {
        0..=15 => BASIC[index as usize],
        16..=231 => {
            let n = index - 16;
            let part = |v| if v == 0 { 0 } else { 55 + 40 * v };
            part(n / 36) << 16 | part(n / 6 % 6) << 8 | part(n % 6)
        }
        232..=255 => (8 + 10 * (index - 232)) * 0x10101,
        _ => index & 0xffffff,
    }
}

fn colors(style: Style, theme: ThemeTokens) -> (u32, Option<u32>) {
    let foreground = style.fg.map_or(theme.text_primary, palette);
    let background = style.bg.map(palette);
    if style.inverse {
        (background.unwrap_or(theme.bg_terminal), Some(foreground))
    } else {
        (foreground, background)
    }
}

struct Span<'a> {
    text: &'a str,
    at: Point<Pixels>,
    width: Pixels,
    fg: u32,
    bg: Option<u32>,
}

pub(super) struct Painter<'a> {
    pub metrics: &'a Metrics,
    pub theme: ThemeTokens,
    pub bounds: Bounds<Pixels>,
    pub window: &'a mut Window,
}

impl Painter<'_> {
    fn spans<'a>(&self, grid: &'a ViewportSnapshot) -> Vec<Span<'a>> {
        let cell = self.metrics.cell;
        let mut spans = Vec::with_capacity(grid.rows.len() + grid.styles.len());
        let mut styles = grid.styles.iter().peekable();
        for (row, line) in grid.rows.iter().enumerate().take(grid.lines) {
            let mut column = 0;
            let mut append = |text: &'a str, style: Style| {
                if text.is_empty() {
                    return;
                }
                let (fg, bg) = colors(style, self.theme);
                let at = position(self.bounds.origin, cell, (column, row));
                let columns = text.width();
                column += columns;
                spans.push(Span {
                    text,
                    at,
                    width: cell.width * columns as f32,
                    fg,
                    bg,
                });
            };
            let mut byte = 0;
            while let Some(style) = styles.next_if(|style| style.row <= row) {
                if style.row != row || style.start < byte || style.start >= style.end {
                    continue;
                }
                let Some(text) = line.get(style.start..style.end) else {
                    continue;
                };
                append(&line[byte..style.start], Style::default());
                append(text, *style);
                byte = style.end;
            }
            append(&line[byte..], Style::default());
        }
        spans
    }

    pub(super) fn draw(&mut self, grid: &ViewportSnapshot, images: &[pictures::Shown]) {
        let cell = self.metrics.cell;
        pictures::draw(images, 0, self.bounds, cell, self.window);
        let spans = self.spans(grid);
        for span in &spans {
            if let Some(bg) = span.bg {
                self.window.paint_quad(fill(
                    Bounds::new(span.at, size(span.width, cell.height)),
                    rgb(bg),
                ));
            }
        }
        pictures::draw(images, 1, self.bounds, cell, self.window);
        for span in spans {
            self.text(span.text, span.at, span.fg);
        }
        pictures::draw(images, 2, self.bounds, cell, self.window);
    }

    fn text(&mut self, text: &str, at: Point<Pixels>, fg: u32) {
        let text = text.trim_end_matches(' ');
        if text.is_empty() {
            return;
        }
        let metrics = self.metrics;
        let run = TextRun {
            len: text.len(),
            font: metrics.font.clone(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self.window.text_system().shape_line(
            text.to_owned().into(),
            metrics.text,
            &[run],
            None,
        );
        let anchors = (!text.is_ascii()).then(|| anchors(text));
        let mut last = None;
        let mut left = px(0.);
        for run in &line.runs {
            for glyph in &run.glyphs {
                let column = anchors
                    .as_ref()
                    .and_then(|map| map.get(glyph.index))
                    .copied()
                    .unwrap_or(glyph.index);
                if last != Some(column) {
                    last = Some(column);
                    left = glyph.position.x;
                }
                let dy = if cfg!(target_os = "macos") {
                    -glyph.position.y
                } else {
                    glyph.position.y
                };
                let origin = at
                    + point(
                        metrics.cell.width * column as f32 + glyph.position.x - left,
                        metrics.baseline + dy,
                    );
                let _ = if glyph.is_emoji {
                    self.window
                        .paint_emoji(origin, run.font_id, glyph.id, metrics.text)
                } else {
                    self.window.paint_glyph(
                        origin,
                        run.font_id,
                        glyph.id,
                        metrics.text,
                        rgb(fg).into(),
                    )
                };
            }
        }
    }

    pub(super) fn cursor(&mut self, cursor: Option<(usize, usize)>, marked: &str) {
        let Some(cursor) = cursor else { return };
        let cell = self.metrics.cell;
        let at = position(self.bounds.origin, cell, cursor);
        if marked.is_empty() {
            self.window.paint_quad(fill(
                Bounds::new(at, size(px(1.5), cell.height)),
                rgb(self.theme.text_primary),
            ));
        } else {
            let text = marked.replace(['\r', '\n'], " ");
            let width = cell.width * text.width().max(1) as f32;
            self.window.paint_quad(fill(
                Bounds::new(at, size(width, cell.height)),
                rgb(self.theme.bg_terminal),
            ));
            self.text(&text, at, self.theme.text_primary);
            self.window.paint_quad(fill(
                Bounds::new(
                    at + point(px(0.), cell.height - px(1.)),
                    size(width, px(1.)),
                ),
                rgb(self.theme.accent_primary),
            ));
        }
    }

    pub(super) fn warning(&mut self, text: &str) {
        let cell = self.metrics.cell;
        let width = cell.width * text.width() as f32;
        let at = point(
            (self.bounds.right() - width).max(self.bounds.left()),
            self.bounds.top(),
        );
        self.window.paint_quad(fill(
            Bounds::new(at, size(width, cell.height)),
            rgb(self.theme.bg_surface),
        ));
        self.text(text, at, self.theme.state_blocked);
    }
}

fn anchors(text: &str) -> Vec<usize> {
    let mut map = vec![0; text.len()];
    let mut column = 0;
    for (byte, cluster) in text.grapheme_indices(true) {
        map[byte..byte + cluster.len()].fill(column);
        column += cluster.width();
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cjk_and_combining_graphemes_preserve_cell_alignment() {
        let text = "A中e\u{301}Z";
        let map = anchors(text);
        assert_eq!(map[text.find('e').unwrap()], 3);
        assert_eq!(map[text.find('\u{301}').unwrap()], 3);
        assert_eq!(map[text.find('Z').unwrap()], 4);
    }
    #[test]
    fn indexed_truecolor_and_inverse() {
        let style = Style {
            fg: Some(196),
            bg: Some(0x1123456),
            inverse: true,
            ..Default::default()
        };
        assert_eq!(
            colors(style, ThemeTokens::dark()),
            (0x123456, Some(0xff0000))
        );
        assert_eq!(palette(232), 0x080808);
    }
}
