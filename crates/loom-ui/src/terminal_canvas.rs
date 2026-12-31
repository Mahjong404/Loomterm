//! Cell-aligned drawing and input on the native GPUI terminal surface.
//! Includes comfortable inner padding, configurable typography, drag/word/line
//! selection, Ctrl+Click URL opening, search highlights, and a thin scrollbar.
mod find;
pub(crate) use find::find_step_delta;
mod input;
mod menu;
mod paint;
mod pictures;
mod pointer;
mod scrollbar;
pub(crate) mod selection;
mod wheel;

use std::{borrow::Cow, collections::BTreeMap, sync::Arc, time::Instant};

use crate::{
    Command, Dispatch, Frame, ThemeTokens, WorkspaceView,
    theme::{CursorKind, LayeredGlass},
};
use gpui::{
    App, Bounds, ContentMask, Context, CursorStyle, ElementInputHandler, Font, FontFeatures,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Pixels, Point, ScrollEvent, Size, StatefulInteractiveElement, Styled, Window, canvas, div,
    point, px, size,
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
    Mouse(loom_api::MouseInput),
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
    pub(crate) drag_pos: Option<Point<Pixels>>,
    pub(crate) edge_scroll_task: Option<gpui::Task<()>>,
    pub(crate) last_cell_size: Size<Pixels>,
    pub(crate) hovered_url: Option<(String, usize, usize, usize, String)>,
    pub(crate) last_grid_bounds: BTreeMap<String, Bounds<Pixels>>,
    panes: BTreeMap<String, Surface>,
}

#[derive(Default)]
struct Surface {
    seen: bool,
    history: HistoryNotice,
    wheel: f32,
    wheel_pending: f32,
    report_rest: f32,
    pressed: Vec<loom_api::MouseButton>,
    tracking: u8,
    last_motion: Option<(CellPos, loom_api::MouseGesture, gpui::Modifiers)>,
    resize: Option<(u16, u16)>,
    pictures: pictures::Pictures,
}

#[derive(Default)]
struct HistoryNotice {
    scrolled: bool,
    until: Option<Instant>,
}

impl HistoryNotice {
    const DURATION: std::time::Duration = std::time::Duration::from_millis(2400);

    fn update(&mut self, grid: &loom_api::ViewportSnapshot, now: Instant) -> bool {
        let lost = self.scrolled && grid.anchor_lost && grid.offset == 0 && !grid.modes.alt_screen;
        self.scrolled = grid.offset > 0 && !grid.modes.alt_screen;
        if lost {
            self.until = Some(now + Self::DURATION);
        } else if self.scrolled || grid.modes.alt_screen || self.until.is_some_and(|end| now >= end)
        {
            self.until = None;
        }
        lost
    }
}

impl ImeState {
    pub(crate) fn update_history_notice(&mut self, frame: &Frame, cx: &mut Context<WorkspaceView>) {
        let Some(pane) = self.panes.get_mut(&frame.target) else {
            return;
        };
        if pane.history.update(&frame.grid, Instant::now()) {
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(HistoryNotice::DURATION)
                    .await;
                let _ = view.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }

    pub(crate) fn show_history_notice(&self, target: &str) -> bool {
        self.panes
            .get(target)
            .and_then(|p| p.history.until)
            .is_some_and(|end| Instant::now() < end)
    }

    pub(crate) fn clear_preedit(&mut self) {
        self.marked.clear();
        self.selected = 0..0;
    }

    pub(crate) fn stop_drag_selection(&mut self) {
        self.dragging_selection = false;
        self.drag_pos = None;
        self.edge_scroll_task = None;
    }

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

impl WorkspaceView {
    pub(crate) fn update_selection_drag(&mut self, pos_px: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.ime.dragging_selection || self.ime.drag_pos.is_none() {
            return;
        }
        let Some(target) = self.ime.selection.as_ref().map(|s| s.target.clone()) else {
            self.ime.stop_drag_selection();
            return;
        };
        let Some(bounds) = self.ime.last_grid_bounds.get(&target).copied() else {
            return;
        };
        let Some(frame) = self.data.frames.get(&target).cloned() else {
            return;
        };
        let cell = self.ime.last_cell_size;
        if cell.width <= px(0.) || cell.height <= px(0.) {
            return;
        }
        self.ime.drag_pos = Some(pos_px);
        let pos = hit_cell(pos_px, bounds, cell, frame.grid.columns, frame.grid.lines);
        if let Some(sel) = &mut self.ime.selection
            && sel.target == target
        {
            sel.update_head(pos, &frame.grid);
        }
        let rel_y = f32::from(pos_px.y - bounds.origin.y) - PAD_Y;
        let overflow =
            selection::edge_scroll_overflow(rel_y, f32::from(cell.height), frame.grid.lines);
        if overflow != 0 && self.ime.edge_scroll_task.is_none() {
            self.ime.edge_scroll_task = Some(cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor()
                        .timer(selection::EDGE_SCROLL_INTERVAL)
                        .await;
                    let keep_going = view
                        .update(cx, |v, cx| v.step_selection_edge_scroll(cx))
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            }));
        } else if overflow == 0 {
            self.ime.edge_scroll_task = None;
        }
        cx.notify();
    }

    pub(crate) fn step_selection_edge_scroll(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.ime.dragging_selection {
            self.ime.edge_scroll_task = None;
            return false;
        }
        let (Some(pos_px), Some(target)) = (
            self.ime.drag_pos,
            self.ime.selection.as_ref().map(|s| s.target.clone()),
        ) else {
            self.ime.edge_scroll_task = None;
            return false;
        };
        let (Some(bounds), Some(frame)) = (
            self.ime.last_grid_bounds.get(&target).copied(),
            self.data.frames.get(&target).cloned(),
        ) else {
            self.ime.edge_scroll_task = None;
            return false;
        };
        let cell = self.ime.last_cell_size;
        let rel_y = f32::from(pos_px.y - bounds.origin.y) - PAD_Y;
        let overflow =
            selection::edge_scroll_overflow(rel_y, f32::from(cell.height), frame.grid.lines);
        if overflow == 0 {
            self.ime.edge_scroll_task = None;
            return false;
        }
        self.send.send(Command::Input(
            target.clone(),
            TerminalInput::Scroll(overflow),
        ));
        let pos = hit_cell(pos_px, bounds, cell, frame.grid.columns, frame.grid.lines);
        if let Some(sel) = &mut self.ime.selection
            && sel.target == target
        {
            sel.update_head(pos, &frame.grid);
        }
        cx.notify();
        true
    }

    pub(crate) fn finish_selection_drag(&mut self, cx: &mut Context<Self>) {
        if !self.ime.dragging_selection {
            return;
        }
        let frame = self.active_frame();
        if let Some(text) = self.ime.finish_selection(
            self.prefs.copy_on_select,
            frame.as_ref().map(|f| (f.target.as_str(), &f.grid)),
        ) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        cx.notify();
    }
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
    tab_id: String,
    pane_id: String,
    frame: Arc<Frame>,
    theme: ThemeTokens,
    glass: LayeredGlass,
    active: bool,
    hovering_link: bool,
    font_family: String,
    font_size: f32,
    line_height: f32,
    cursor_kind: CursorKind,
    search: Option<SearchResult>,
    scroll_tail_tip: &'static str,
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
    let frame_down = frame.clone();
    let frame_move = frame.clone();
    let scroll_bar = scrollbar::scrollbar(
        target.clone(),
        frame.grid.history_size,
        frame.grid.offset,
        frame.grid.lines,
        theme,
        send.clone(),
        window,
        cx,
    );
    let return_tail_pill = (frame.grid.offset > 0).then(|| {
        let t_tail = target.clone();
        let s_tail = send.clone();
        let offset = frame.grid.offset;
        crate::ui_tokens::popover_surface(theme, glass)
            .id(format!("term-tail-{target}"))
            .absolute()
            .bottom(px(10.))
            .right(px(14.))
            .px_2p5()
            .py(px(3.))
            .rounded(px(crate::ui_tokens::RADIUS_CTRL))
            .border_1()
            .border_color(glass.border_strong(theme))
            .text_size(px(11.))
            .text_color(gpui::rgb(theme.text_secondary))
            .cursor_pointer()
            .hover(move |s| {
                s.bg(glass.hover_overlay(theme))
                    .text_color(gpui::rgb(theme.text_primary))
            })
            .tooltip(ely_gpui_component::primitives::Tooltip::text(
                scroll_tail_tip,
            ))
            .on_click(move |_, _, cx| {
                s_tail.send(Command::Input(
                    t_tail.clone(),
                    TerminalInput::ScrollAbsolute(0),
                ));
                cx.stop_propagation();
            })
            .child(format!("↓ {offset}"))
    });
    let wheel_frame = frame.clone();
    let wheel = cx.listener(move |view, event: &ScrollEvent, window, cx| {
        if view.blocked() {
            return;
        }
        let grid = &wheel_frame.grid;
        let reporting =
            pointer::reports(grid.modes, wheel_frame.control, event.modifiers.shift, true);
        let Some(bounds) = view.ime.last_grid_bounds.get(&target).copied() else {
            return;
        };
        let Some(pane) = view.ime.panes.get_mut(&target) else {
            return;
        };
        let mut local = 0.;
        let rest = if reporting {
            &mut pane.report_rest
        } else {
            &mut local
        };
        let Some(steps) = wheel::lines(
            rest,
            event,
            cell.height,
            grid.lines,
            reporting,
            loom_platform::wheel_settings,
        ) else {
            return;
        };
        cx.stop_propagation();
        if reporting {
            if steps != 0 {
                let gesture = loom_api::MouseGesture::Wheel {
                    steps: steps as i16,
                    alternate: grid.modes.mouse_tracking == 0,
                };
                let pos = hit_cell(event.position, bounds, cell, grid.columns, grid.lines);
                view.report_mouse(&wheel_frame, pos, event.modifiers, gesture);
            }
            return;
        }
        if grid.history_size == 0 {
            return;
        }
        let lines = steps as f32 + local;
        if view.prefs.reduced_motion || cx.reduce_motion() || !window.is_window_active() {
            pane.wheel += lines;
            pane.wheel_pending = 0.0;
            let delta = pane.wheel.trunc() as i32;
            pane.wheel -= delta as f32;
            if delta != 0 {
                view.send
                    .send(Command::Input(target.clone(), TerminalInput::Scroll(delta)));
            }
        } else {
            // Queue delta here; prepaint drains smoothly and schedules frames in a valid phase.
            pane.wheel_pending = (pane.wheel_pending + lines).clamp(-120.0, 120.0);
            cx.notify();
        }
    });
    let surface_id = format!("term-surface-{}", frame.target);
    let surface = div()
        .id(surface_id)
        .relative()
        .size_full()
        .overflow_hidden()
        .cursor(if hovering_link {
            CursorStyle::PointingHand
        } else {
            CursorStyle::IBeam
        })
        .on_scroll(wheel)
        .on_any_mouse_down(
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
                if event.button == MouseButton::Left
                    && mod_link
                    && let Some(line) = frame_down.grid.rows.get(pos.row)
                    && let Some((_, _, url)) = selection::url_at(line, pos.col)
                {
                    cx.open_url(&url);
                    cx.stop_propagation();
                    return;
                }
                if pointer::reports(
                    frame_down.grid.modes,
                    frame_down.control,
                    event.modifiers.shift,
                    false,
                ) {
                    if let Some(button) = pointer::button(event.button) {
                        window.focus(&view.focus, cx);
                        view.ime.stop_drag_selection();
                        view.focus_pane_for_selection(tab_id.clone(), pane_id.clone(), cx);
                        if let Some(pane) = view.ime.panes.get_mut(&target_down)
                            && !pane.pressed.contains(&button)
                        {
                            pane.last_motion = None;
                            pane.pressed.push(button);
                            view.report_mouse(
                                &frame_down,
                                pos,
                                event.modifiers,
                                loom_api::MouseGesture::Press(button),
                            );
                        }
                        cx.stop_propagation();
                    }
                    return;
                }
                if event.button != MouseButton::Left {
                    return;
                }
                window.focus(&view.focus, cx);
                view.ime.stop_drag_selection();
                view.ime.last_cell_size = cell;
                view.ime.start_selection(
                    &target_down,
                    &frame_down.grid,
                    pos,
                    event.click_count,
                    event.position,
                );
                // Select clicked pane WITHOUT wiping the brand-new selection, and stop bubbling to leaf.
                view.focus_pane_for_selection(tab_id.clone(), pane_id.clone(), cx);
                if !frame_down.control {
                    view.send
                        .send(Command::TakeControl(frame_down.target.clone()));
                }
                cx.stop_propagation();
                cx.notify();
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
                view.update_selection_drag(event.position, cx);
                return;
            }
            if !view.blocked()
                && pointer::reports(
                    frame_move.grid.modes,
                    frame_move.control,
                    event.modifiers.shift,
                    false,
                )
                && let Some(pane) = view.ime.panes.get_mut(&target_move)
                && let Some(gesture) =
                    pointer::motion(pane.tracking, &pane.pressed, event.pressed_button)
                && pane.last_motion.replace((pos, gesture, event.modifiers))
                    != Some((pos, gesture, event.modifiers))
            {
                view.report_mouse(&frame_move, pos, event.modifiers, gesture);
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
        }));
    let surface = [MouseButton::Left, MouseButton::Middle, MouseButton::Right]
        .into_iter()
        .fold(surface, |surface, button| {
            let release = || {
                let f = frame.clone();
                cx.listener(move |view, event: &gpui::MouseUpEvent, _, cx| {
                    if button == MouseButton::Left {
                        view.finish_selection_drag(cx);
                    }
                    view.release_mouse(&f, cell, event);
                })
            };
            surface
                .on_mouse_up(button, release())
                .on_mouse_up_out(button, release())
        });
    surface
        .child(
            canvas(
                move |bounds, window, cx| {
                    fit.update(cx, |view, _| {
                        let grid = &projection.grid;
                        let blocked = view.blocked() || view.popup_open();
                        view.ime
                            .last_grid_bounds
                            .insert(projection.target.clone(), bounds);
                        if active {
                            view.ime.last_cell_size = cell;
                        }
                        if let Some(sel) = &mut view.ime.selection
                            && sel.target == projection.target
                        {
                            sel.sync_row_cache(grid);
                            if !selection::selection_alive_for(
                                sel,
                                &projection.target,
                                grid,
                                view.ime.dragging_selection,
                            ) {
                                view.ime.selection = None;
                                view.ime.stop_drag_selection();
                            }
                        }
                        let pane = view.ime.panes.entry(projection.target.clone()).or_default();
                        pane.seen = true;
                        let tracking = if projection.control {
                            grid.modes.mouse_tracking
                        } else {
                            0
                        };
                        if pane.tracking != tracking {
                            pane.tracking = tracking;
                            pane.pressed.clear();
                            pane.last_motion = None;
                            pane.report_rest = 0.;
                        }
                        if pane.wheel_pending.abs() > 0.05 {
                            if view.prefs.reduced_motion || !window.is_window_active() {
                                pane.wheel += pane.wheel_pending;
                                pane.wheel_pending = 0.0;
                            } else {
                                let step = pane.wheel_pending * 0.42;
                                pane.wheel += if pane.wheel_pending.abs() < 0.65 {
                                    let rest = pane.wheel_pending;
                                    pane.wheel_pending = 0.0;
                                    rest
                                } else {
                                    pane.wheel_pending -= step;
                                    step
                                };
                                window.request_animation_frame();
                            }
                            let delta = pane.wheel.trunc() as i32;
                            pane.wheel -= delta as f32;
                            if delta != 0 {
                                send.send(Command::Input(
                                    projection.target.clone(),
                                    TerminalInput::Scroll(delta),
                                ));
                            }
                        }
                        let next_ext = extent(bounds.size, cell);
                        if !view.shell.resize_deferred()
                            && let Some(resize) = pane.resize(
                                projection.control,
                                next_ext,
                                (grid.columns, grid.lines),
                            )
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
                    let dragging_this = view.ime.dragging_selection
                        && view
                            .ime
                            .selection
                            .as_ref()
                            .is_some_and(|s| s.target == frame.target);
                    let accepts = active
                        && frame.control
                        && !view.blocked()
                        && !view.popup_open()
                        && !view.find_input_focused(window, cx);
                    if dragging_this {
                        // GPUI requires `window.on_mouse_event` inside `paint` (clears each frame),
                        // matching ELYTerminal's `pointer::follow_drag`.
                        let drag_move_view = input.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble {
                                return;
                            }
                            drag_move_view.update(cx, |v, cx| {
                                if event.pressed_button == Some(MouseButton::Left) {
                                    v.update_selection_drag(event.position, cx);
                                } else {
                                    v.finish_selection_drag(cx);
                                }
                            });
                        });
                        let drag_up_view = input.clone();
                        window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble
                                || event.button != MouseButton::Left
                            {
                                return;
                            }
                            drag_up_view.update(cx, |v, cx| v.finish_selection_drag(cx));
                        });
                    }
                    let view = input.read(cx);
                    let marked = if accepts {
                        view.ime.marked.as_str()
                    } else {
                        ""
                    };
                    let sel =
                        view.ime.selection.as_ref().filter(|s| {
                            selection::selection_valid_for(s, &frame.target, &frame.grid)
                        });
                    let hover_url = view
                        .ime
                        .hovered_url
                        .as_ref()
                        .filter(|(t, ..)| *t == frame.target)
                        .map(|(_, r, s, e, _)| (*r, *s, *e));
                    let warning = if frame.grid.text_truncated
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
                    let cursor_visual = if !accepts || !window.is_window_active() {
                        paint::CursorVisual::Unfocused
                    } else if frame.grid.cursor.is_none()
                        || view.prefs.reduced_motion
                        || cx.reduce_motion()
                        || !window.is_visible()
                    {
                        paint::CursorVisual::Focused { visible: true }
                    } else {
                        let now = std::time::Instant::now();
                        let is_pasting = view
                            .pasting_target
                            .as_ref()
                            .is_some_and(|(t, until)| *t == frame.target && *until > now);
                        let idle = now.saturating_duration_since(view.last_keystroke);
                        if is_pasting {
                            window.request_animation_frame();
                            let phase_ms = (now.duration_since(view.started).as_millis() / 320) % 2;
                            paint::CursorVisual::Pasting {
                                visible: phase_ms == 0,
                            }
                        } else if idle < std::time::Duration::from_millis(500) {
                            window.request_animation_frame();
                            paint::CursorVisual::Focused { visible: true }
                        } else {
                            // Crisp native terminal blink (530ms on / 530ms off).
                            window.request_animation_frame();
                            let elapsed_ms = idle.as_millis().saturating_sub(500);
                            paint::CursorVisual::Focused {
                                visible: (elapsed_ms / 530).is_multiple_of(2),
                            }
                        }
                    };
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        let mut painter = paint::Painter {
                            metrics: &metrics,
                            theme,
                            bounds: inner_bounds,
                            window,
                        };
                        painter.draw(&frame.grid, &images, sel, search.as_ref(), hover_url);
                        painter.cursor(frame.grid.cursor, marked, cursor_kind, cursor_visual);
                        if let Some(warning) = warning {
                            painter.warning(warning);
                        }
                    });
                },
            )
            .size_full(),
        )
        .children(return_tail_pill)
        .children(scroll_bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_history_notice_requires_scrollback_and_expires_even_with_new_frames() {
        let mut notice = HistoryNotice::default();
        let now = Instant::now();
        let mut grid = loom_api::ViewportSnapshot {
            anchor_lost: true,
            ..Default::default()
        };
        assert!(!notice.update(&grid, now));
        grid.offset = 5;
        grid.anchor_lost = false;
        notice.update(&grid, now);
        grid.offset = 0;
        assert!(!notice.update(&grid, now));
        grid.offset = 10;
        notice.update(&grid, now);
        grid.offset = 0;
        grid.anchor_lost = true;
        assert!(notice.update(&grid, now));
        grid.anchor_lost = false;
        assert!(!notice.update(&grid, now));
        assert!(notice.until.is_some());
        notice.update(&grid, now + HistoryNotice::DURATION);
        assert!(notice.until.is_none());
        grid.offset = 4;
        notice.update(&grid, now);
        grid.modes.alt_screen = true;
        grid.offset = 0;
        grid.anchor_lost = true;
        assert!(!notice.update(&grid, now));
    }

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
