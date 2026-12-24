//! Bounded projection of the authoritative terminal viewport.

use std::{io, ops::Range};

use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::{Column, Line, Point},
    selection::SelectionRange,
    term::{
        Term, TermMode,
        cell::{Cell, Flags, Hyperlink},
        color::{COUNT, Colors},
    },
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};

mod graphics;
mod publisher;
pub use graphics::{ImagePage, ImagePlacement, ImageRef};
pub use publisher::{Publisher, StaleCapture, SurfaceUpdate};

pub const MAX_COLUMNS: usize = 512;
pub const MAX_LINES: usize = 256;
pub const MAX_CELLS: usize = 65_536;
const MAX_CELL_EXTRA: usize = 8 * 1024;
pub(crate) const MAX_SURFACE_EXTRA: usize = 2 * 1024 * 1024;
const MAX_CHUNK_CELLS: usize = 1024;
// Leave room for the surrounding RPC result and its instance and request IDs.
const MAX_CHUNK_CELLS_JSON: usize = 60 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum SurfaceColor {
    Named(u16),
    Indexed(u8),
    Rgb([u8; 3]),
}

impl From<Color> for SurfaceColor {
    fn from(color: Color) -> Self {
        match color {
            Color::Named(named) => Self::Named(named as u16),
            Color::Indexed(index) => Self::Indexed(index),
            Color::Spec(rgb) => Self::Rgb([rgb.r, rgb.g, rgb.b]),
        }
    }
}

impl SurfaceColor {
    pub fn to_color(self) -> Option<Color> {
        use NamedColor::*;
        const ANSI: [NamedColor; 16] = [
            Black,
            Red,
            Green,
            Yellow,
            Blue,
            Magenta,
            Cyan,
            White,
            BrightBlack,
            BrightRed,
            BrightGreen,
            BrightYellow,
            BrightBlue,
            BrightMagenta,
            BrightCyan,
            BrightWhite,
        ];
        const DEFAULTS: [NamedColor; 13] = [
            Foreground,
            Background,
            Cursor,
            DimBlack,
            DimRed,
            DimGreen,
            DimYellow,
            DimBlue,
            DimMagenta,
            DimCyan,
            DimWhite,
            BrightForeground,
            DimForeground,
        ];
        Some(match self {
            Self::Named(index) => Color::Named(*match index {
                0..=15 => ANSI.get(usize::from(index))?,
                256..=268 => DEFAULTS.get(usize::from(index - 256))?,
                _ => return None,
            }),
            Self::Indexed(index) => Color::Indexed(index),
            Self::Rgb([r, g, b]) => Color::Spec(Rgb { r, g, b }),
        })
    }
}

fn default_fg() -> SurfaceColor {
    SurfaceColor::Named(NamedColor::Foreground as u16)
}

fn default_bg() -> SurfaceColor {
    SurfaceColor::Named(NamedColor::Background as u16)
}

fn is_default_fg(color: &SurfaceColor) -> bool {
    *color == default_fg()
}

fn is_default_bg(color: &SurfaceColor) -> bool {
    *color == default_bg()
}

fn is_zero(flags: &u16) -> bool {
    *flags == 0
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceLink {
    pub id: String,
    pub uri: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceCell {
    #[serde(rename = "g")]
    pub glyph: char,
    #[serde(
        rename = "f",
        default = "default_fg",
        skip_serializing_if = "is_default_fg"
    )]
    pub foreground: SurfaceColor,
    #[serde(
        rename = "b",
        default = "default_bg",
        skip_serializing_if = "is_default_bg"
    )]
    pub background: SurfaceColor,
    #[serde(rename = "s", default, skip_serializing_if = "is_zero")]
    pub flags: u16,
    #[serde(rename = "m", default, skip_serializing_if = "Vec::is_empty")]
    pub combining: Vec<char>,
    #[serde(rename = "u", default, skip_serializing_if = "Option::is_none")]
    pub underline: Option<SurfaceColor>,
    #[serde(rename = "l", default, skip_serializing_if = "Option::is_none")]
    pub hyperlink: Option<SurfaceLink>,
}

impl SurfaceCell {
    pub(crate) fn extra_size(&self) -> usize {
        self.hyperlink
            .as_ref()
            .map_or(0, |link| link.id.len().saturating_add(link.uri.len()))
            .saturating_add(std::mem::size_of_val(self.combining.as_slice()))
    }

    fn capture(cell: &Cell, extra_remaining: &mut usize) -> Self {
        // Preserve base cells when optional metadata exceeds the capture budget.
        let limit = MAX_CELL_EXTRA.min(*extra_remaining);
        let combining = cell.zerowidth().unwrap_or_default();
        let combining = &combining[..combining.len().min(limit / size_of::<char>())];
        let mark_bytes = std::mem::size_of_val(combining);
        let hyperlink = cell.hyperlink().and_then(|link| {
            let bytes = link.id().len().saturating_add(link.uri().len());
            (bytes <= limit - mark_bytes).then(|| {
                *extra_remaining -= bytes;
                SurfaceLink {
                    id: link.id().into(),
                    uri: link.uri().into(),
                }
            })
        });
        *extra_remaining -= mark_bytes;
        Self {
            glyph: cell.c,
            foreground: cell.fg.into(),
            background: cell.bg.into(),
            flags: cell.flags.bits(),
            combining: combining.to_vec(),
            underline: cell.underline_color().map(Into::into),
            hyperlink,
        }
    }

    /// Convert to the existing renderer's input cell without creating a terminal engine.
    pub fn to_cell(&self) -> anyhow::Result<Cell> {
        ensure!(
            self.extra_size() <= MAX_CELL_EXTRA,
            "terminal surface exceeds its cell data budget"
        );
        let mut cell = Cell {
            c: self.glyph,
            fg: self
                .foreground
                .to_color()
                .context("invalid foreground color")?,
            bg: self
                .background
                .to_color()
                .context("invalid background color")?,
            flags: Flags::from_bits(self.flags).context("invalid terminal cell flags")?,
            extra: None,
        };
        for &mark in &self.combining {
            cell.push_zerowidth(mark);
        }
        if let Some(color) = self.underline {
            cell.set_underline_color(Some(color.to_color().context("invalid underline color")?));
        }
        if let Some(link) = &self.hyperlink {
            cell.set_hyperlink(Some(Hyperlink::new(Some(&link.id), link.uri.clone())));
        }
        Ok(cell)
    }
}

/// Grid coordinates use negative line numbers for history, as the terminal does.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfacePoint {
    pub line: i32,
    pub column: usize,
}

impl From<Point> for SurfacePoint {
    fn from(point: Point) -> Self {
        Self {
            line: point.line.0,
            column: point.column.0,
        }
    }
}

impl From<SurfacePoint> for Point {
    fn from(point: SurfacePoint) -> Self {
        Self::new(Line(point.line), Column(point.column))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceShape {
    Block,
    Underline,
    Beam,
    HollowBlock,
    Hidden,
}

impl From<CursorShape> for SurfaceShape {
    fn from(shape: CursorShape) -> Self {
        match shape {
            CursorShape::Block => Self::Block,
            CursorShape::Underline => Self::Underline,
            CursorShape::Beam => Self::Beam,
            CursorShape::HollowBlock => Self::HollowBlock,
            CursorShape::Hidden => Self::Hidden,
        }
    }
}

impl From<SurfaceShape> for CursorShape {
    fn from(shape: SurfaceShape) -> Self {
        match shape {
            SurfaceShape::Block => Self::Block,
            SurfaceShape::Underline => Self::Underline,
            SurfaceShape::Beam => Self::Beam,
            SurfaceShape::HollowBlock => Self::HollowBlock,
            SurfaceShape::Hidden => Self::Hidden,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceCursor {
    pub point: SurfacePoint,
    pub shape: SurfaceShape,
    pub blinking: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceSelection {
    pub start: SurfacePoint,
    pub end: SurfacePoint,
    pub block: bool,
}

impl From<SelectionRange> for SurfaceSelection {
    fn from(range: SelectionRange) -> Self {
        Self {
            start: range.start.into(),
            end: range.end.into(),
            block: range.is_block,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceHeader {
    pub revision: u64,
    pub grid_epoch: u64,
    pub columns: usize,
    pub lines: usize,
    pub display_offset: usize,
    pub history_size: usize,
    pub cursor: SurfaceCursor,
    pub selection: Option<SurfaceSelection>,
    pub modes: u32,
    pub color_overrides: Vec<(usize, [u8; 3])>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImagePlacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<Box<SurfaceSearch>>,
}

pub(crate) const MAX_SEARCH_MATCHES: usize = 256;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceSearch {
    pub query: String,
    pub matches: Vec<SurfaceMatch>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceMatch {
    pub start: SurfacePoint,
    pub end: SurfacePoint,
    pub current: bool,
}

pub fn cell_count(columns: usize, lines: usize) -> anyhow::Result<usize> {
    ensure!(
        (1..=MAX_COLUMNS).contains(&columns) && (1..=MAX_LINES).contains(&lines),
        "terminal surface dimensions exceed the viewport bounds"
    );
    let count = columns * lines;
    ensure!(count <= MAX_CELLS, "terminal surface has too many cells");
    Ok(count)
}

impl SurfaceHeader {
    /// Check a received header and return the expected number of viewport cells.
    pub fn viewport_cell_count(&self) -> anyhow::Result<usize> {
        let count = cell_count(self.columns, self.lines)?;
        let history = i32::try_from(self.history_size).context("terminal history is too large")?;
        ensure!(
            history <= i32::MAX - self.lines as i32,
            "terminal history is too large"
        );
        ensure!(
            self.display_offset <= self.history_size,
            "invalid terminal display offset"
        );
        let contains = |point: SurfacePoint| {
            (-history..self.lines as i32).contains(&point.line) && point.column < self.columns
        };
        ensure!(
            contains(self.cursor.point),
            "invalid terminal cursor position"
        );
        if let Some(selection) = self.selection {
            let start = Point::from(selection.start);
            let end = Point::from(selection.end);
            ensure!(
                contains(selection.start) && contains(selection.end) && start <= end,
                "invalid terminal selection"
            );
        }
        graphics::validate(&self.images)?;
        if let Some(search) = &self.search {
            let top = -(self.display_offset as i32);
            let bottom = top + self.lines as i32;
            ensure!(
                !search.query.is_empty()
                    && search.query.len() <= 512
                    && search.matches.len() <= MAX_SEARCH_MATCHES
                    && search.matches.iter().all(|hit| {
                        contains(hit.start)
                            && contains(hit.end)
                            && hit.start.line < bottom
                            && hit.end.line >= top
                            && Point::from(hit.start) <= Point::from(hit.end)
                    }),
                "invalid terminal search projection"
            );
        }
        Ok(count)
    }

    /// Decode an assembled viewport into the cells the native renderer already understands.
    pub fn decode_cells(&self, cells: &[SurfaceCell]) -> anyhow::Result<Vec<Cell>> {
        ensure!(
            self.viewport_cell_count()? == cells.len(),
            "terminal surface cell count does not match its dimensions"
        );
        let mut remaining = MAX_SURFACE_EXTRA;
        cells
            .iter()
            .map(|cell| {
                remaining = remaining
                    .checked_sub(cell.extra_size())
                    .context("terminal surface exceeds its extra data budget")?;
                cell.to_cell()
            })
            .collect()
    }

    pub fn colors(&self) -> anyhow::Result<Colors> {
        ensure!(
            self.color_overrides.len() <= COUNT,
            "too many terminal color overrides"
        );
        let mut colors = Colors::default();
        for &(index, [r, g, b]) in &self.color_overrides {
            ensure!(index < COUNT, "invalid terminal color index");
            ensure!(colors[index].is_none(), "duplicate terminal color index");
            colors[index] = Some(Rgb { r, g, b });
        }
        Ok(colors)
    }
}

/// An immutable capture kept by the publisher while its pages are fetched.
#[derive(Clone, Debug)]
pub struct Surface {
    pub header: SurfaceHeader,
    cells: Vec<SurfaceCell>,
    pixels: graphics::Pixels,
}

impl PartialEq for Surface {
    fn eq(&self, other: &Self) -> bool {
        self.header == other.header && self.cells == other.cells
    }
}

impl Eq for Surface {}

/// A contiguous region of row-major cells, starting at a zero-based cell offset.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceChunk {
    pub revision: u64,
    pub start: usize,
    pub cells: Vec<SurfaceCell>,
    /// The next offset in the requested range, or completion of that range.
    pub next: Option<usize>,
}

/// Changed rows of a new surface whose viewport still maps to the previous one.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SurfaceDelta {
    pub base_revision: u64,
    pub header: SurfaceHeader,
    pub rows: Vec<usize>,
}

impl Surface {
    /// Read a coherent viewport. Encode or compare the resulting capture after releasing Term.
    pub fn capture<T: EventListener>(term: &Term<T>, revision: u64) -> anyhow::Result<Self> {
        let (columns, lines) = (term.columns(), term.screen_lines());
        let count = cell_count(columns, lines)?;
        let content = term.renderable_content();
        let header = SurfaceHeader {
            revision,
            grid_epoch: 0,
            columns,
            lines,
            display_offset: content.display_offset,
            history_size: term.grid().history_size(),
            cursor: SurfaceCursor {
                point: content.cursor.point.into(),
                shape: content.cursor.shape.into(),
                blinking: term.cursor_style().blinking,
            },
            selection: content.selection.map(Into::into),
            modes: content.mode.bits(),
            color_overrides: (0..COUNT)
                .filter_map(|index| content.colors[index].map(|Rgb { r, g, b }| (index, [r, g, b])))
                .collect(),
            images: Vec::new(),
            search: None,
        };
        header.viewport_cell_count()?;
        let mut cells = Vec::with_capacity(count);
        let mut extra_remaining = MAX_SURFACE_EXTRA;
        for indexed in content.display_iter {
            cells.push(SurfaceCell::capture(indexed.cell, &mut extra_remaining));
        }
        ensure!(cells.len() == count, "terminal viewport cell count changed");
        Ok(Self {
            header,
            cells,
            pixels: Default::default(),
        })
    }

    pub(crate) fn capture_pty(pty: &loomterm_runtime::term::Pty) -> anyhow::Result<Self> {
        Self::capture_pty_with(pty, |_, _| {})
    }

    pub(crate) fn capture_pty_with(
        pty: &loomterm_runtime::term::Pty,
        decorate: impl FnOnce(&Term<loomterm_runtime::term::Listener>, &mut SurfaceHeader),
    ) -> anyhow::Result<Self> {
        let term = pty.term.lock();
        let mut surface = Self::capture(&term, 0)?;
        decorate(&term, &mut surface.header);
        let shared = pty.graphics();
        if shared.has_placements() {
            let runs = if shared.has_virtual_placements() {
                loomterm_runtime::term::graphics::runs(&term)
            } else {
                Vec::new()
            };
            (surface.header.images, surface.pixels) = graphics::capture(shared.shown(
                &runs,
                surface.header.display_offset,
                (surface.header.columns, surface.header.lines),
            ));
        }
        Ok(surface)
    }

    pub fn cells(&self) -> &[SurfaceCell] {
        &self.cells
    }

    pub fn chunk(&self, start: usize) -> anyhow::Result<SurfaceChunk> {
        self.chunk_range(start..self.cells.len())
    }

    pub fn row_chunk(&self, row: usize, start: usize) -> anyhow::Result<SurfaceChunk> {
        ensure!(
            cell_count(self.header.columns, self.header.lines)? == self.cells.len(),
            "terminal surface cell count does not match its dimensions"
        );
        ensure!(row < self.header.lines, "invalid terminal surface row");
        let row_start = row * self.header.columns;
        ensure!(
            start < self.header.columns,
            "invalid terminal surface column"
        );
        self.chunk_range(row_start + start..row_start + self.header.columns)
    }

    fn chunk_range(&self, range: Range<usize>) -> anyhow::Result<SurfaceChunk> {
        let cells = self
            .cells
            .get(range.clone())
            .context("invalid surface page")?;
        let mut bytes = 0;
        let mut taken = 0;
        for cell in cells.iter().take(MAX_CHUNK_CELLS) {
            let mut size = JsonSize(0);
            serde_json::to_writer(&mut size, cell)?;
            bytes += size.0 + 1;
            if bytes > MAX_CHUNK_CELLS_JSON {
                break;
            }
            taken += 1;
        }
        ensure!(
            taken > 0 || cells.is_empty(),
            "terminal cell cannot fit in a surface page"
        );
        let end = range.start + taken;
        Ok(SurfaceChunk {
            revision: self.header.revision,
            start: range.start,
            cells: self.cells[range.start..end].to_vec(),
            next: (end < range.end).then_some(end),
        })
    }

    /// Return a row patch manifest, or request a full capture when row coordinates have shifted.
    pub fn delta(&self, previous: &Self) -> Option<SurfaceDelta> {
        let header = &self.header;
        let base = &previous.header;
        if header.revision <= base.revision
            || header.columns != base.columns
            || header.lines != base.lines
            || cell_count(header.columns, header.lines).ok()? != self.cells.len()
            || self.cells.len() != previous.cells.len()
            || header.display_offset != base.display_offset
            || (header.modes ^ base.modes) & TermMode::ALT_SCREEN.bits() != 0
        {
            return None;
        }
        let rows: Vec<_> = self
            .cells
            .chunks_exact(header.columns)
            .zip(previous.cells.chunks_exact(base.columns))
            .enumerate()
            .filter_map(|(row, (new, old))| (new != old).then_some(row))
            .collect();
        (rows.len() < header.lines).then(|| SurfaceDelta {
            base_revision: base.revision,
            header: header.clone(),
            rows,
        })
    }
}

struct JsonSize(usize);

impl io::Write for JsonSize {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "surface_tests.rs"]
mod tests;
