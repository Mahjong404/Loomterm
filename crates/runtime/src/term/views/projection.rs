use super::*;
use crate::term::graphics::{CellBounds, Picture, bounded_runs};
use alacritty_terminal::term::{Term, TermMode, cell::Flags};
use alacritty_terminal::vte::ansi::Color;
use serde::Serialize;

const TEXT: usize = 256 * 1024;
const PLACEMENTS: usize = 128;
const PIXELS: usize = 64 * 1024 * 1024;
const ANIMATED: usize = 64;
const ANIMATED_PIXELS: usize = 32 * 1024 * 1024;
const MAX_RUNS: usize = 4096;

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub revision: u64,
    pub offset: usize,
    /// True until the client explicitly navigates again. Rows follow the tail.
    pub anchor_lost: bool,
    pub rows: Vec<String>,
    /// UTF-8 row byte offsets. Only non-default styles occupy this bounded list.
    pub styles: Vec<Style>,
    pub styles_truncated: bool,
    pub columns: usize,
    pub lines: usize,
    pub images: Vec<Placement>,
    pub modes: Modes,
    /// Column and row relative to the view, both zero-based.
    pub cursor: Option<(usize, usize)>,
    pub text_truncated: bool,
    pub images_truncated: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Style {
    pub row: usize,
    pub start: usize,
    pub end: usize,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub inverse: bool,
}

/// Palette entries occupy 0..=255. RGB uses a tag above the low 24 bits.
fn encode_color(color: Color) -> Option<u32> {
    match color {
        Color::Named(n) if (n as usize) < 16 => Some(n as u32),
        Color::Named(_) => None,
        Color::Indexed(n) => Some(n.into()),
        Color::Spec(c) => Some(u32::from_be_bytes([1, c.r, c.g, c.b])),
    }
}

#[derive(Default)]
struct Styles {
    runs: Vec<Style>,
    truncated: bool,
}

impl Styles {
    fn push(&mut self, style: Style) {
        if self.truncated || (style.fg.is_none() && style.bg.is_none() && !style.inverse) {
            return;
        }
        if let Some(previous) = self.runs.last_mut()
            && previous.row == style.row
            && previous.end == style.start
            && (previous.fg, previous.bg, previous.inverse) == (style.fg, style.bg, style.inverse)
        {
            previous.end = style.end;
        } else if self.runs.len() < 1024 {
            self.runs.push(style);
        } else {
            self.truncated = true;
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Modes {
    pub application_cursor: bool,
    pub bracketed_paste: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Placement {
    pub version: u64,
    pub byte_len: usize,
    pub width: u32,
    pub height: u32,
    /// X, Y, width, height in cells.
    pub whole: [f32; 4],
    pub clip: [f32; 4],
    pub layer: u8,
}

fn bounds(b: CellBounds) -> [f32; 4] {
    [b.origin.x, b.origin.y, b.size.width, b.size.height]
}

#[derive(Default)]
struct Projection {
    pixels: BTreeMap<u64, Weak<Vec<u8>>>,
    bytes: usize,
    animated: usize,
    animated_bytes: usize,
    images: Vec<Placement>,
    truncated: bool,
}

impl Projection {
    fn reserve(&mut self, picture: &Picture<'_>) -> bool {
        if self.pixels.contains_key(&picture.version) {
            return true;
        }
        let size = picture.rgba.len();
        if size > PIXELS - self.bytes {
            return false;
        }
        if picture.animation.is_some() {
            if self.animated == ANIMATED || size > ANIMATED_PIXELS - self.animated_bytes {
                return false;
            }
            self.animated += 1;
            self.animated_bytes += size;
        }
        self.pixels
            .insert(picture.version, Arc::downgrade(picture.rgba));
        self.bytes += size;
        true
    }

    fn collect<T>(&mut self, term: &Term<T>, graphics: &Shared, offset: usize) {
        if !graphics.has_placements() {
            return;
        }
        let runs = if graphics.has_virtual_placements() {
            let mut runs = bounded_runs(term, offset, MAX_RUNS + 1);
            self.truncated = runs.len() > MAX_RUNS;
            runs.truncate(MAX_RUNS);
            runs
        } else {
            Vec::new()
        };
        for shown in graphics.shown(&runs, offset, (term.columns(), term.screen_lines())) {
            if self.images.len() == PLACEMENTS {
                self.truncated = true;
                break;
            }
            let picture = shown.picture;
            if !self.reserve(&picture) {
                self.truncated = true;
                continue;
            }
            self.images.push(Placement {
                version: picture.version,
                byte_len: picture.rgba.len(),
                width: picture.width,
                height: picture.height,
                whole: bounds(shown.whole),
                clip: bounds(shown.clip),
                layer: shown.layer as u8,
            });
        }
    }
}

fn rows<T>(term: &Term<T>, offset: usize, styles: &mut Styles) -> (Vec<String>, bool) {
    let mut rows = Vec::with_capacity(term.screen_lines());
    let mut remaining = TEXT;
    for y in 0..term.screen_lines() {
        let mut row = String::new();
        let mut preserve = 0;
        let line = &term.grid()[Line(y as i32 - offset as i32)];
        for cell in line {
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let start = row.len();
            for c in std::iter::once(cell.c).chain(cell.zerowidth().into_iter().flatten().copied())
            {
                if c.len_utf8() > remaining {
                    rows.push(row);
                    return (rows, true);
                }
                row.push(c);
                remaining -= c.len_utf8();
            }
            let style = Style {
                row: y,
                start,
                end: row.len(),
                fg: encode_color(cell.fg),
                bg: encode_color(cell.bg),
                inverse: cell.flags.contains(Flags::INVERSE),
            };
            if style.bg.is_some() || style.inverse || style.fg.is_some() {
                preserve = row.len();
                styles.push(style);
            }
        }
        row.truncate(row.trim_end_matches(' ').len().max(preserve));
        rows.push(row);
    }
    (rows, false)
}

impl Views {
    /// Fetches a bounded projection. No subscriptions retain the serialized
    /// result or the rows of any previous snapshot.
    pub fn snapshot(&self, pty: &Pty, id: &str) -> io::Result<Snapshot> {
        self.check(pty)?;
        let term = pty.term.lock();
        let columns = term.columns();
        let lines = term.screen_lines();
        if columns.saturating_mul(lines) > MAX_CELLS {
            return Err(invalid("viewport exceeds cell budget"));
        }
        let mut graphics = pty.graphics();
        let view = graphics.observers.subscribe(id)?;
        if view.anchor.offset() > term.history_size() {
            view.anchor = Anchor::Lost;
        }
        let anchor_lost = matches!(view.anchor, Anchor::Lost);
        let offset = view.anchor.offset();
        let mut projection = Projection::default();
        projection.collect(&term, &graphics, offset);
        let observers = &mut graphics.observers;
        let revision = observers
            .revision
            .checked_add(1)
            .ok_or_else(|| io::Error::other("viewport revisions exhausted"))?;
        observers.revision = revision;
        let view = observers
            .views
            .get_mut(id)
            .expect("view registered under lock");
        view.pixels = projection.pixels;
        view.revision = Some(revision);
        drop(graphics);
        let mode = *term.mode();
        let point = term.grid().cursor.point;
        let row = point.line.0 + offset as i32;
        let cursor = (mode.contains(TermMode::SHOW_CURSOR) && (0..lines as i32).contains(&row))
            .then_some((point.column.0, row as usize));
        let mut styles = Styles::default();
        let (rows, text_truncated) = rows(&term, offset, &mut styles);
        Ok(Snapshot {
            revision,
            offset,
            anchor_lost,
            rows,
            styles: styles.runs,
            styles_truncated: styles.truncated,
            columns,
            lines,
            images: projection.images,
            modes: Modes {
                application_cursor: mode.contains(TermMode::APP_CURSOR),
                bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            },
            cursor,
            text_truncated,
            images_truncated: projection.truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };

    #[test]
    fn pixel_and_animation_limits_charge_each_version_once() {
        let pixels = Arc::new(vec![1, 2, 3, 255]);
        let mut picture = Picture {
            version: 1,
            animation: Some(10),
            width: 1,
            height: 1,
            rgba: &pixels,
        };
        let mut frame = Projection {
            bytes: PIXELS - 4,
            animated: ANIMATED - 1,
            animated_bytes: ANIMATED_PIXELS - 4,
            ..Projection::default()
        };
        assert!(frame.reserve(&picture));
        assert!(frame.reserve(&picture));
        assert_eq!(frame.animated, ANIMATED);
        assert_eq!(frame.animated_bytes, ANIMATED_PIXELS);
        assert_eq!(frame.bytes, PIXELS);
        picture.version = 2;
        assert!(!frame.reserve(&picture));
        frame.bytes = 0;
        assert!(!frame.reserve(&picture));
        frame.animated = 0;
        assert!(!frame.reserve(&picture));
        picture.animation = None;
        assert!(frame.reserve(&picture));
        assert_eq!(Arc::strong_count(&pixels), 1);
    }

    #[test]
    fn viewport_rows_skip_wide_spacers_and_bound_combining_marks() {
        let mut term = Term::new(Config::default(), &TermSize::new(12, 3), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, "宽a\u{301}字".as_bytes());
        let (text, truncated) = rows(&term, 0, &mut Styles::default());
        assert!(!truncated);
        assert_eq!(text[0], "宽a\u{301}字");
        parser.advance(&mut term, "\u{301}".repeat(TEXT / 2).as_bytes());
        let (text, truncated) = rows(&term, 0, &mut Styles::default());
        assert!(truncated);
        assert!(text.iter().map(String::len).sum::<usize>() <= TEXT);
    }

    #[test]
    fn color_runs_use_utf8_boundaries_including_combining_marks() {
        let mut term = Term::new(Config::default(), &TermSize::new(12, 3), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, "a\x1b[31m宽b\u{301}\x1b[0mc".as_bytes());
        let mut styles = Styles::default();
        let (text, _) = rows(&term, 0, &mut styles);
        assert_eq!(styles.runs.len(), 1);
        let run = styles.runs[0];
        assert_eq!(run.fg, Some(1));
        assert_eq!(&text[run.row][run.start..run.end], "宽b\u{301}");
    }
}
