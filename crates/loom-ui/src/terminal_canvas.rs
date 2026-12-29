//! Cell-aligned drawing and input on the native GPUI terminal surface.
//! Includes comfortable inner padding, configurable typography, drag/word/line
//! selection, Ctrl+Click URL opening, search highlights, and a thin scrollbar.
mod find;
mod input;
mod menu;
mod paint;
mod pictures;
mod scrollbar;
pub(crate) mod selection;

use std::{borrow::Cow, collections::BTreeMap, sync::Arc, time::Instant};

use crate::{
    Command, Dispatch, Frame, ThemeTokens, WorkspaceView,
    theme::{CursorKind, LayeredGlass},
};
use gpui::{
    App, Bounds, ContentMask, Context, CursorStyle, ElementInputHandler, Font, FontFeatures,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Pixels, Point, ScrollDelta, ScrollEvent, Size, Styled, Window, canvas, div, point, px, size,
};
use loom_api::SearchResult;
use selection::{CellPos, Selection};

pub const PAD_X: f32 = 12.0;
pub const PAD_Y: f32 = 10.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalInput {
    Key { key: String, modifiers: u8 },
    Resize { columns: u16, rows: u16 },
    Paste { revision: u64, text: String },
    Scroll(i32),
    ScrollAbsolute(usize),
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
    pub(crate) selection: Option<Selection>,
    pub(crate) dragging_selection: bool,
    pub(crate) hovered_url: Option<(String, usize, usize, usize, String)>,
    pub(crate) last_grid_bounds: BTreeMap<String, Bounds<Pixels>>,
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

pub(super) struct Metrics {
    pub font: Font,
    pub text: Pixels,
    pub baseline: Pixels,
    pub cell: Size<Pixels>,
}

impl Metrics {
    fn measure(window: &Window, family: &str, font_size: f32, line_height: f32) -> Self {
        let family = if family.trim().is_empty() {
            "JetBrainsMono Nerd Font Mono"
        } else {
            family
        };
        let font = Font {
            family: family.to_owned().into(),
            features: FontFeatures::disable_ligatures(),
            ..Font::default()
        };
        let text = px(font_size.clamp(9.0, 24.0));
        let system = window.text_system();
        let id = system.resolve_font(&font);
        let advance = system.advance(id, text, 'M').map_or(text, |s| s.width);
        let scale = window.scale_factor();
        let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale).max(px(1.));
        let ascent = system.ascent(id, text);
        let descent = system.descent(id, text).abs();
        let cell = size(
            snap(advance),
            snap((text * line_height.clamp(1.1, 2.0)).max(ascent + descent)),
        );
        Self {
            font,
            text,
            baseline: (cell.height - ascent - descent) / 2. + ascent,
            cell,
        }
    }
}

fn extent(bounds: Size<Pixels>, cell: Size<Pixels>) -> (u16, u16) {
    let inner_w = (bounds.width - px(PAD_X * 2.0)).max(cell.width * 2.0);
    let inner_h = (bounds.height - px(PAD_Y * 2.0)).max(cell.height);
    let columns = ((inner_w / cell.width).floor() as u16).max(2);
    let max_rows = (256 * 1024 / usize::from(columns)).min(u16::MAX as usize) as u16;
    (
        columns,
        ((inner_h / cell.height).floor() as u16).clamp(1, max_rows),
    )
}

fn position(
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    (column, row): (usize, usize),
) -> Point<Pixels> {
    origin + point(cell.width * column as f32, cell.height * row as f32)
}

fn hit_cell(
    point_px: Point<Pixels>,
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    cols: usize,
    rows: usize,
) -> CellPos {
    let rx = (f32::from(point_px.x - bounds.origin.x) - PAD_X).max(0.0);
    let ry = (f32::from(point_px.y - bounds.origin.y) - PAD_Y).max(0.0);
    let col = (rx / f32::from(cell.width).max(1.0)).floor() as usize;
    let row = (ry / f32::from(cell.height).max(1.0)).floor() as usize;
    CellPos {
        row: row.min(rows.saturating_sub(1)),
        col: col.min(cols),
    }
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

#[allow(clippy::too_many_arguments)]
pub fn terminal_canvas(
    frame: Arc<Frame>,
    theme: ThemeTokens,
    _glass: LayeredGlass,
    active: bool,
    hovering_link: bool,
    font_family: String,
    font_size: f32,
    line_height: f32,
    cursor_kind: CursorKind,
    search: Option<SearchResult>,
    send: Dispatch,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement + use<> {
    let metrics = Metrics::measure(window, &font_family, font_size, line_height);
    let cell = metrics.cell;
    let fit = cx.entity();
    let input = fit.clone();
    let projection = frame.clone();
    let target = frame.target.clone();
    let target_down = target.clone();
    let target_move = target.clone();
    let target_up = target.clone();
    let frame_down = frame.clone();
    let frame_move = frame.clone();
    let scroll_bar = scrollbar::scrollbar(
        target.clone(),
        frame.grid.history_size,
        frame.grid.offset,
        frame.grid.lines,
        theme,
        send.clone(),
        cx,
    );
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
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .cursor(if hovering_link {
            CursorStyle::PointingHand
        } else {
            CursorStyle::IBeam
        })
        .on_scroll(wheel)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                if view.blocked() {
                    return;
                }
                let Some(bounds) = view.ime.last_grid_bounds.get(&target_down).copied() else {
                    return;
                };
                let pos = hit_cell(
                    event.position,
                    bounds,
                    cell,
                    frame_down.grid.columns,
                    frame_down.grid.lines,
                );
                let mod_link = if cfg!(target_os = "macos") {
                    event.modifiers.platform
                } else {
                    event.modifiers.control
                };
                if mod_link
                    && let Some(line) = frame_down.grid.rows.get(pos.row)
                    && let Some((_, _, url)) = selection::url_at(line, pos.col)
                {
                    cx.open_url(&url);
                    cx.stop_propagation();
                    return;
                }
                window.focus(&view.focus, cx);
                match event.click_count {
                    2 => {
                        if let Some(line) = frame_down.grid.rows.get(pos.row) {
                            let (s, e) = selection::word_bounds_at(line, pos.col);
                            view.ime.selection = Some(Selection {
                                target: target_down.clone(),
                                anchor: CellPos {
                                    row: pos.row,
                                    col: s,
                                },
                                head: CellPos {
                                    row: pos.row,
                                    col: e,
                                },
                            });
                            view.ime.dragging_selection = false;
                            cx.notify();
                        }
                    }
                    3 => {
                        view.ime.selection = Some(Selection {
                            target: target_down.clone(),
                            anchor: CellPos {
                                row: pos.row,
                                col: 0,
                            },
                            head: CellPos {
                                row: pos.row,
                                col: frame_down.grid.columns,
                            },
                        });
                        view.ime.dragging_selection = false;
                        cx.notify();
                    }
                    _ => {
                        view.ime.selection = Some(Selection {
                            target: target_down.clone(),
                            anchor: pos,
                            head: pos,
                        });
                        view.ime.dragging_selection = true;
                        cx.notify();
                    }
                }
            }),
        )
        .on_mouse_move(cx.listener(move |view, event: &MouseMoveEvent, _, cx| {
            let Some(bounds) = view.ime.last_grid_bounds.get(&target_move).copied() else {
                return;
            };
            let pos = hit_cell(
                event.position,
                bounds,
                cell,
                frame_move.grid.columns,
                frame_move.grid.lines,
            );
            if view.ime.dragging_selection && event.pressed_button == Some(MouseButton::Left) {
                if let Some(sel) = &mut view.ime.selection
                    && sel.target == target_move
                {
                    sel.head = pos;
                    cx.notify();
                }
                return;
            }
            let mod_link = if cfg!(target_os = "macos") {
                event.modifiers.platform
            } else {
                event.modifiers.control
            };
            let next_url = mod_link
                .then(|| frame_move.grid.rows.get(pos.row))
                .flatten()
                .and_then(|line| selection::url_at(line, pos.col))
                .map(|(s, e, url)| (target_move.clone(), pos.row, s, e, url));
            if view.ime.hovered_url != next_url {
                view.ime.hovered_url = next_url;
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |view, _, _, cx| {
                if view.ime.dragging_selection {
                    view.ime.dragging_selection = false;
                    if let Some(sel) = &view.ime.selection
                        && sel.target == target_up
                    {
                        if sel.is_empty() {
                            view.ime.selection = None;
                        } else if view.prefs.copy_on_select {
                            view.copy_active_selection(cx);
                        }
                    }
                    cx.notify();
                }
            }),
        )
        .child(
            canvas(
                move |bounds, window, cx| {
                    fit.update(cx, |view, _| {
                        let grid = &projection.grid;
                        let blocked = view.blocked();
                        view.ime
                            .last_grid_bounds
                            .insert(projection.target.clone(), bounds);
                        let pane = view.ime.panes.entry(projection.target.clone()).or_default();
                        pane.seen = true;
                        let next_ext = extent(bounds.size, cell);
                        if let Some(resize) =
                            pane.resize(projection.control, next_ext, (grid.columns, grid.lines))
                        {
                            if !view.show_status && active {
                                view.resize_pill = Some((
                                    format!("{} × {}", next_ext.0, next_ext.1),
                                    Instant::now(),
                                ));
                            }
                            send.send(Command::Input(projection.target.clone(), resize));
                        }
                        let images = pane.pictures.sync(&projection, window);
                        let inner_origin = bounds.origin + point(px(PAD_X), px(PAD_Y));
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
                                position(inner_origin, cell, grid.cursor.unwrap_or_default()),
                                cell,
                            ));
                        }
                        images
                    })
                },
                move |bounds, images, window, cx| {
                    let view = input.read(cx);
                    let accepts = active && frame.control && !view.blocked() && !view.find.open;
                    let marked = if accepts {
                        view.ime.marked.as_str()
                    } else {
                        ""
                    };
                    let sel = view
                        .ime
                        .selection
                        .as_ref()
                        .filter(|s| s.target == frame.target && !s.is_empty());
                    let hover_url = view
                        .ime
                        .hovered_url
                        .as_ref()
                        .filter(|(t, ..)| *t == frame.target)
                        .map(|(_, r, s, e, _)| (*r, *s, *e));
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
                    let inner_bounds = Bounds::new(
                        bounds.origin + point(px(PAD_X), px(PAD_Y)),
                        size(
                            (bounds.size.width - px(PAD_X * 2.0)).max(px(1.0)),
                            (bounds.size.height - px(PAD_Y * 2.0)).max(px(1.0)),
                        ),
                    );
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        let mut painter = paint::Painter {
                            metrics: &metrics,
                            theme,
                            bounds: inner_bounds,
                            window,
                        };
                        painter.draw(&frame.grid, &images, sel, search.as_ref(), hover_url);
                        if accepts {
                            painter.cursor(frame.grid.cursor, marked, cursor_kind);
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
        .children(scroll_bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_is_subtracted_before_cell_extent() {
        let cell = size(px(8.), px(16.));
        let padded = size(px(640. + PAD_X * 2.0), px(448. + PAD_Y * 2.0));
        assert_eq!(extent(padded, cell), (80, 28));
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
