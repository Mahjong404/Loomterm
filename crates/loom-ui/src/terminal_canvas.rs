//! Cell-aligned drawing and input on the native GPUI terminal surface.
//! The provider has already projected history and image clips at the view's
//! scroll offset. Skipping those rows a second time would lose visible lines.
mod input;
mod paint;
mod pictures;

use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

use crate::{Command, Dispatch, Frame, ThemeTokens, WorkspaceView};
use gpui::{
    App, Bounds, ContentMask, Context, ElementInputHandler, Font, FontFeatures, InteractiveElement,
    IntoElement, ParentElement, Pixels, Point, ScrollDelta, ScrollEvent, Size, Styled, Window,
    canvas, div, fill, point, px, rgb, size,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalInput {
    Key { key: String, modifiers: u8 },
    Resize { columns: u16, rows: u16 },
    Paste { revision: u64, text: String },
    Scroll(i32),
}

pub fn register_fonts(cx: &mut App) {
    if let Err(e) = cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/JetBrainsMono-Bold.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/JetBrainsMono-Italic.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/JetBrainsMono-BoldItalic.ttf"
        )),
    ]) {
        eprintln!("Cannot register Loomterm fonts: {e}");
    }
}

#[derive(Default)]
pub(crate) struct ImeState {
    target: Option<String>,
    marked: String,
    selected: std::ops::Range<usize>,
    caret: Option<Bounds<Pixels>>,
    panes: BTreeMap<String, Surface>,
}

#[derive(Default)]
struct Surface {
    seen: bool,
    wheel: f32,
    resize: Option<(u16, u16)>,
    pictures: pictures::Pictures,
}

impl ImeState {
    pub(crate) fn begin_frame(&mut self, window: &mut Window) {
        self.panes.retain(|_, pane| {
            if std::mem::take(&mut pane.seen) {
                return true;
            }
            pane.pictures.release(window);
            false
        });
    }
}

struct Metrics {
    font: Font,
    text: Pixels,
    baseline: Pixels,
    cell: Size<Pixels>,
}

impl Metrics {
    fn measure(window: &Window) -> Self {
        let font = Font {
            family: "JetBrainsMono Nerd Font Mono".into(),
            features: FontFeatures::disable_ligatures(),
            ..Font::default()
        };
        let text = px(14.);
        let system = window.text_system();
        let id = system.resolve_font(&font);
        let advance = system.advance(id, text, 'M').map_or(text, |s| s.width);
        let scale = window.scale_factor();
        let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale).max(px(1.));
        let ascent = system.ascent(id, text);
        let descent = system.descent(id, text).abs();
        let cell = size(snap(advance), snap((text * 1.38).max(ascent + descent)));
        Self {
            font,
            text,
            baseline: (cell.height - ascent - descent) / 2. + ascent,
            cell,
        }
    }
}

fn extent(bounds: Size<Pixels>, cell: Size<Pixels>) -> (u16, u16) {
    let columns = ((bounds.width / cell.width).floor() as u16).max(2);
    let max_rows = (256 * 1024 / usize::from(columns)).min(u16::MAX as usize) as u16;
    (
        columns,
        ((bounds.height / cell.height).floor() as u16).clamp(1, max_rows),
    )
}

fn position(
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    (column, row): (usize, usize),
) -> Point<Pixels> {
    origin + point(cell.width * column as f32, cell.height * row as f32)
}

impl Surface {
    fn resize(
        &mut self,
        control: bool,
        extent: (u16, u16),
        current: (usize, usize),
    ) -> Option<TerminalInput> {
        if !control {
            self.resize = None;
            return None;
        }
        let (columns, rows) = extent;
        if current == (usize::from(columns), usize::from(rows)) {
            self.resize = None;
            return None;
        }
        (self.resize.replace(extent) != Some(extent))
            .then_some(TerminalInput::Resize { columns, rows })
    }
}

pub fn terminal_canvas(
    frame: Arc<Frame>,
    theme: ThemeTokens,
    active: bool,
    send: Dispatch,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement + use<> {
    let metrics = Metrics::measure(window);
    let cell = metrics.cell;
    let fit = cx.entity();
    let input = fit.clone();
    let projection = frame.clone();
    let target = frame.target.clone();
    let wheel = cx.listener(move |view, event: &ScrollEvent, _, cx| {
        if view.blocked() {
            return;
        }
        let lines = match event.delta {
            ScrollDelta::Pixels(d) => d.y / cell.height,
            ScrollDelta::Lines(d) => d.y * if cfg!(target_os = "macos") { 3. } else { 1. },
        };
        let Some(pane) = view.ime.panes.get_mut(&target) else {
            return;
        };
        pane.wheel += lines;
        let delta = pane.wheel.trunc() as i32;
        pane.wheel -= delta as f32;
        if delta != 0 {
            view.send
                .send(Command::Input(target.clone(), TerminalInput::Scroll(delta)));
        }
        cx.stop_propagation();
    });
    div().size_full().overflow_hidden().on_scroll(wheel).child(
        canvas(
            move |bounds, window, cx| {
                fit.update(cx, |view, _| {
                    let grid = &projection.grid;
                    let blocked = view.blocked();
                    let pane = view.ime.panes.entry(projection.target.clone()).or_default();
                    pane.seen = true;
                    if let Some(resize) = pane.resize(
                        projection.control,
                        extent(bounds.size, cell),
                        (grid.columns, grid.lines),
                    ) {
                        send.send(Command::Input(projection.target.clone(), resize));
                    }
                    let images = pane.pictures.sync(&projection, window);
                    if active {
                        let ime = &mut view.ime;
                        if blocked
                            || !projection.control
                            || ime.target.as_ref() != Some(&projection.target)
                        {
                            ime.marked.clear();
                            ime.selected = 0..0;
                            ime.target = Some(projection.target.clone());
                        }
                        ime.caret = Some(Bounds::new(
                            position(bounds.origin, cell, grid.cursor.unwrap_or_default()),
                            cell,
                        ));
                    }
                    images
                })
            },
            move |bounds, images, window, cx| {
                let view = input.read(cx);
                let accepts = active && frame.control && !view.blocked();
                let marked = if accepts {
                    view.ime.marked.as_str()
                } else {
                    ""
                };
                let warning = if frame.grid.anchor_lost {
                    Some(view.tr(crate::i18n::Key::HistoryExpiredFollowingOutput))
                } else if frame.grid.text_truncated
                    || frame.grid.styles_truncated
                    || frame.grid.images_truncated
                {
                    Some(view.tr(crate::i18n::Key::PartialFrame))
                } else {
                    None
                };
                if accepts {
                    window.handle_input(
                        &view.focus,
                        ElementInputHandler::new(bounds, input.clone()),
                        cx,
                    );
                }
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    window.paint_quad(fill(bounds, rgb(theme.bg_terminal)));
                    let mut painter = paint::Painter {
                        metrics: &metrics,
                        theme,
                        bounds,
                        window,
                    };
                    painter.draw(&frame.grid, &images);
                    if accepts {
                        painter.cursor(frame.grid.cursor, marked);
                    }
                    if let Some(warning) = warning {
                        painter.warning(warning);
                    } else if frame.grid.offset > 0 {
                        painter.warning(&format!("↑ {}", frame.grid.offset));
                    }
                });
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_then_row_and_status_bar_recovery() {
        let cell = size(px(8.), px(16.));
        assert_eq!(
            position(point(px(0.), px(0.)), cell, (11, 3)),
            point(px(88.), px(48.))
        );
        assert_eq!(extent(size(px(640.), px(448.)), cell), (80, 28));
        assert_eq!(extent(size(px(640.), px(480.)), cell), (80, 30));
        assert_eq!(extent(size(px(1.), px(1.)), cell), (2, 1));
    }

    #[test]
    fn only_controlling_view_resizes_and_coalesces_unchanged_extents() {
        let mut pane = Surface::default();
        assert!(pane.resize(false, (80, 24), (90, 30)).is_none());
        assert!(pane.resize(true, (80, 24), (90, 30)).is_some());
        assert!(pane.resize(true, (80, 24), (90, 30)).is_none());
        assert!(pane.resize(true, (80, 24), (80, 24)).is_none());
    }
}
