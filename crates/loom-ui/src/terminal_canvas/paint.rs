//! Terminal style runs use UTF-8 byte offsets. Resolve display columns before
//! shaping so fallback fonts cannot move subsequent cells.
use super::{Metrics, ThemeTokens, pictures, position, selection::Selection};
use crate::theme::{CursorKind, with_alpha};

#[derive(Clone, Copy, Debug)]
pub(super) enum CursorVisual {
    Focused { visible: bool },
    Unfocused,
    Pasting { visible: bool },
}
use gpui::{
    Bounds, FontStyle, FontWeight, Pixels, Point, TextRun, Window, fill, point, px, rgb, size,
};
use loom_api::{
    STYLE_BOLD, STYLE_DIM, STYLE_ITALIC, STYLE_STRIKEOUT, STYLE_UNDERLINE, SearchResult, Style,
    ViewportSnapshot,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn palette(index: u32, theme: ThemeTokens) -> u32 {
    match index {
        0..=15 => theme.ansi[index as usize],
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
    let mut foreground = style.fg.map_or(theme.text_primary, |c| palette(c, theme));
    if style.flags & STYLE_DIM != 0 {
        foreground = blend(foreground, theme.bg_terminal, 0.45);
    }
    let background = style.bg.map(|c| palette(c, theme));
    if style.inverse {
        (background.unwrap_or(theme.bg_terminal), Some(foreground))
    } else {
        (foreground, background)
    }
}

fn blend(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let ca = ((a >> shift) & 0xff) as f32;
        let cb = ((b >> shift) & 0xff) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

struct Span<'a> {
    text: &'a str,
    at: Point<Pixels>,
    width: Pixels,
    fg: u32,
    bg: Option<u32>,
    flags: u8,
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
                    flags: style.flags,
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

    pub(super) fn draw(
        &mut self,
        grid: &ViewportSnapshot,
        images: &[pictures::Shown],
        selection: Option<&Selection>,
        search: Option<&SearchResult>,
        hover_url: Option<(usize, usize, usize)>,
    ) {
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
        if let Some(res) = search {
            for h in &res.highlights {
                let at = position(self.bounds.origin, cell, (h.start_col, h.row));
                let w = cell.width * h.end_col.saturating_sub(h.start_col) as f32;
                let color = if h.active {
                    with_alpha(self.theme.state_blocked, 0.45)
                } else {
                    with_alpha(self.theme.state_blocked, 0.22)
                };
                self.window
                    .paint_quad(fill(Bounds::new(at, size(w, cell.height)), color));
            }
        }
        if let Some(sel) = selection {
            for row in 0..grid.lines {
                if let Some((s, e)) =
                    sel.col_range_for_row(row, grid.lines, grid.offset, grid.columns)
                {
                    let at = position(self.bounds.origin, cell, (s, row));
                    let w = cell.width * (e - s) as f32;
                    self.window.paint_quad(fill(
                        Bounds::new(at, size(w, cell.height)),
                        with_alpha(self.theme.selection_bg, 0.78),
                    ));
                }
            }
        }
        pictures::draw(images, 1, self.bounds, cell, self.window);
        for span in spans {
            self.text(span.text, span.at, span.fg, span.flags);
            if span.flags & STYLE_UNDERLINE != 0 {
                self.window.paint_quad(fill(
                    Bounds::new(
                        span.at + point(px(0.), cell.height - px(2.)),
                        size(span.width, px(1.)),
                    ),
                    rgb(span.fg),
                ));
            }
            if span.flags & STYLE_STRIKEOUT != 0 {
                self.window.paint_quad(fill(
                    Bounds::new(
                        span.at + point(px(0.), cell.height * 0.52),
                        size(span.width, px(1.)),
                    ),
                    rgb(span.fg),
                ));
            }
        }
        if let Some((row, s, e)) = hover_url {
            let at = position(self.bounds.origin, cell, (s, row));
            let w = cell.width * e.saturating_sub(s) as f32;
            self.window.paint_quad(fill(
                Bounds::new(at + point(px(0.), cell.height - px(2.)), size(w, px(1.5))),
                rgb(self.theme.accent_primary),
            ));
        }
        pictures::draw(images, 2, self.bounds, cell, self.window);
    }

    fn text(&mut self, text: &str, at: Point<Pixels>, fg: u32, flags: u8) {
        let text = text.trim_end_matches(' ');
        if text.is_empty() {
            return;
        }
        let metrics = self.metrics;
        let mut font = metrics.font.clone();
        if flags & STYLE_BOLD != 0 {
            font.weight = FontWeight::BOLD;
        }
        if flags & STYLE_ITALIC != 0 {
            font.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: text.len(),
            font,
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

    pub(super) fn cursor(
        &mut self,
        cursor: Option<(usize, usize)>,
        marked: &str,
        kind: CursorKind,
        visual: CursorVisual,
    ) {
        let Some(cursor) = cursor else { return };
        let cell = self.metrics.cell;
        let at = position(self.bounds.origin, cell, cursor);
        if marked.is_empty() {
            match visual {
                CursorVisual::Unfocused => {
                    // Calm hollow outline on unfocused panes so active focus stays unmistakable.
                    self.window.paint_quad(gpui::outline(
                        Bounds::new(at, size(cell.width.max(px(6.)), cell.height)),
                        with_alpha(self.theme.cursor, 0.42),
                        gpui::BorderStyle::Solid,
                    ));
                }
                CursorVisual::Focused { visible } | CursorVisual::Pasting { visible } => {
                    if !visible {
                        return;
                    }
                    let base_color = if matches!(visual, CursorVisual::Pasting { .. }) {
                        self.theme.state_blocked
                    } else {
                        self.theme.cursor
                    };
                    let width_bar = if matches!(visual, CursorVisual::Pasting { .. }) {
                        px(3.0)
                    } else {
                        px(2.0)
                    };
                    match kind {
                        CursorKind::Bar => self.window.paint_quad(fill(
                            Bounds::new(at, size(width_bar, cell.height)),
                            rgb(base_color),
                        )),
                        CursorKind::Block => self.window.paint_quad(fill(
                            Bounds::new(at, size(cell.width, cell.height)),
                            with_alpha(base_color, 0.78),
                        )),
                        CursorKind::Underline => self.window.paint_quad(fill(
                            Bounds::new(
                                at + point(px(0.), cell.height - px(2.5)),
                                size(cell.width, px(2.5)),
                            ),
                            rgb(base_color),
                        )),
                    }
                }
            }
        } else {
            let text = marked.replace(['\r', '\n'], " ");
            let width = cell.width * text.width().max(1) as f32;
            self.window.paint_quad(fill(
                Bounds::new(at, size(width, cell.height)),
                rgb(self.theme.bg_terminal),
            ));
            self.text(&text, at, self.theme.text_primary, 0);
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
        self.text(text, at, self.theme.state_blocked, 0);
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
        assert_eq!(palette(232, ThemeTokens::dark()), 0x080808);
    }
}
