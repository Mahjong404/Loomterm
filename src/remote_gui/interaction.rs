use super::*;
use alacritty_terminal::{
    index::{Column, Line, Point as GridPoint},
    selection::SelectionRange,
    term::cell::{Cell, Flags},
};
use ely_gpui_component::{
    buttons::{ButtonVariant, IconButton},
    forms::{Input, InputEvent},
    i18n::text,
    primitives::IconName,
    theme::ControlSize,
};
use gpui::{ClipboardItem, Div, Focusable, Modifiers, MouseMoveEvent, StatefulInteractiveElement};
use loomterm_runtime::term::mouse::{self, Button, Format, Gesture, MouseMode, Report, Tracking};

#[derive(Default)]
pub(super) struct Pointer {
    anchor: Option<GridPoint>,
    end: Option<GridPoint>,
    down: Option<Button>,
    last: Option<usize>,
    drag_cell: Option<usize>,
}

impl Pointer {
    fn range(&self) -> Option<SelectionRange> {
        let (a, b) = (self.anchor?, self.end?);
        Some(SelectionRange {
            start: a.min(b),
            end: a.max(b),
            is_block: false,
        })
    }

    pub(super) fn update_viewport(&mut self, old: &SurfaceHeader, new: &SurfaceHeader) {
        if old.grid_epoch != new.grid_epoch
            || old.columns != new.columns
            || old.lines != new.lines
            || (old.modes ^ new.modes) & TermMode::ALT_SCREEN.bits() != 0
        {
            *self = Self::default();
        } else if old.display_offset != new.display_offset {
            self.last = None;
            if self.down == Some(Button::Left)
                && let Some(index) = self.drag_cell
            {
                self.end = Some(grid_point(new, index));
            }
        }
    }
}

fn grid_point(header: &SurfaceHeader, index: usize) -> GridPoint {
    GridPoint::new(
        Line((index / header.columns) as i32 - header.display_offset as i32),
        Column(index % header.columns),
    )
}

fn visible_index(header: &SurfaceHeader, point: GridPoint) -> Option<usize> {
    let row = usize::try_from(point.line.0 + header.display_offset as i32).ok()?;
    (row < header.lines && point.column.0 < header.columns)
        .then_some(row * header.columns + point.column.0)
}

fn copy_text(cells: &[Cell], columns: usize, selection: std::ops::RangeInclusive<usize>) -> String {
    let mut result = String::new();
    let mut row_start = 0;
    let last = *selection.end();
    for index in selection {
        let cell = &cells[index];
        if !cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            result.push(cell.c);
            result.extend(cell.zerowidth().unwrap_or_default().iter().copied());
        }
        if (index + 1).is_multiple_of(columns)
            && index != last
            && !cell.flags.contains(Flags::WRAPLINE)
        {
            result.truncate(row_start + result[row_start..].trim_end_matches(' ').len());
            result.push('\n');
            row_start = result.len();
        }
    }
    result
}

impl RemoteTerminal {
    pub(super) fn reproject(&mut self) {
        let Some((header, cells)) = &self.viewport else {
            return;
        };
        let selection = self.pointer.range();
        match header.colors().and_then(|colors| {
            let ink = Ink::new(&self.theme, &colors);
            let wash = self.theme.cursor;
            let lit = header
                .search
                .as_ref()
                .filter(|result| self.search_query.as_ref() == Some(&result.query))
                .into_iter()
                .flat_map(|result| &result.matches)
                .map(|hit| {
                    (
                        GridPoint::from(hit.start)..=GridPoint::from(hit.end),
                        wash.opacity(if hit.current { 0.55 } else { 0.25 }),
                    )
                })
                .collect::<Vec<_>>();
            Ok((
                ink,
                remote_frame(header, cells, &ink, &colors, selection, &lit)?,
            ))
        }) {
            Ok((ink, frame)) => {
                self.ink = ink;
                self.frame = Rc::new(frame);
                self.notice = None;
            }
            Err(error) => self.notice = Some(format!("{error:#}")),
        }
    }

    pub(super) fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.is_focused(window) && window.is_window_active();
        if focused && !self.focused && !self.standalone && self.visible {
            let _ = self.connection.send(
                None,
                Command::Viewports {
                    visible: self.viewport_group.to_vec(),
                    focused: self.active.clone(),
                },
            );
        }
        if self.focused != focused && self.modes.contains(TermMode::FOCUS_IN_OUT) {
            self.send(Command::FocusReport(focused), cx);
        }
        self.focused = focused;
        if !focused {
            self.pointer.down = None;
            self.desktop.discard_write();
        }
        cx.notify();
    }

    fn cell(&self, position: Point<Pixels>) -> Option<(usize, usize, usize)> {
        let (bounds, cell) = self.geometry?;
        let (header, _) = self.viewport.as_ref()?;
        let col = (((position.x - bounds.origin.x) / cell.width) as usize).min(header.columns - 1);
        let row = (((position.y - bounds.origin.y) / cell.height) as usize).min(header.lines - 1);
        Some((col, row, row * header.columns + col))
    }

    fn report(
        &mut self,
        button: Option<Button>,
        gesture: Gesture,
        cell: (usize, usize),
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        if modifiers.shift {
            return false;
        }
        let tracking = if self.modes.contains(TermMode::MOUSE_MOTION) {
            Tracking::Any
        } else if self.modes.contains(TermMode::MOUSE_DRAG) {
            Tracking::Button
        } else if self.modes.contains(TermMode::MOUSE_REPORT_CLICK) {
            Tracking::Normal
        } else {
            Tracking::Off
        };
        let format = if self.modes.contains(TermMode::SGR_MOUSE) {
            Format::Sgr
        } else if self.modes.contains(TermMode::UTF8_MOUSE) {
            Format::Utf8
        } else {
            Format::X10
        };
        if let Some(bytes) = mouse::encode(
            &Report {
                button,
                gesture,
                cell,
                shift: modifiers.shift,
                ctrl: modifiers.control,
                alt: modifiers.alt,
            },
            MouseMode { tracking, format },
        ) {
            let command = if !self.standalone
                && gesture == Gesture::Press
                && matches!(button, Some(Button::Left | Button::Middle | Button::Right))
            {
                Command::MousePress(bytes)
            } else {
                Command::Input(bytes)
            };
            self.send(command, cx);
            return true;
        }
        false
    }

    pub(super) fn interactive_grid(&self, grid: impl IntoElement, cx: &Context<Self>) -> Div {
        let mut area = div().flex_1().min_h_0().overflow_hidden().child(grid);
        for (mouse, button) in [
            (MouseButton::Left, Button::Left),
            (MouseButton::Right, Button::Right),
            (MouseButton::Middle, Button::Middle),
        ] {
            area = area
                .on_mouse_down(
                    mouse,
                    cx.listener(move |view, event: &gpui::MouseDownEvent, window, cx| {
                        window.focus(&view.focus, cx);
                        let Some((col, row, idx)) = view.cell(event.position) else {
                            return;
                        };
                        view.pointer.down = Some(button);
                        view.pointer.last = Some(idx);
                        if !view.report(
                            Some(button),
                            Gesture::Press,
                            (col, row),
                            event.modifiers,
                            cx,
                        ) && button == Button::Left
                        {
                            view.pointer.anchor = view
                                .viewport
                                .as_ref()
                                .map(|(header, _)| grid_point(header, idx));
                            view.pointer.end = None;
                            view.pointer.drag_cell = Some(idx);
                            view.reproject();
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_up(
                    mouse,
                    cx.listener(move |view, event: &gpui::MouseUpEvent, _, cx| {
                        if let Some((col, row, _)) = view.cell(event.position) {
                            view.report(
                                Some(button),
                                Gesture::Release,
                                (col, row),
                                event.modifiers,
                                cx,
                            );
                        }
                        view.pointer.down = None;
                    }),
                );
        }
        area.on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
            let Some((col, row, idx)) = view.cell(event.position) else {
                return;
            };
            if event.pressed_button.is_none() {
                view.pointer.down = None;
            }
            if view.pointer.last == Some(idx) {
                return;
            }
            view.pointer.last = Some(idx);
            if !view.report(
                view.pointer.down,
                Gesture::Motion,
                (col, row),
                event.modifiers,
                cx,
            ) && view.pointer.down == Some(Button::Left)
                && view.pointer.anchor.is_some()
            {
                view.pointer.end = view
                    .viewport
                    .as_ref()
                    .map(|(header, _)| grid_point(header, idx));
                view.pointer.drag_cell = Some(idx);
                view.reproject();
                cx.notify();
            }
        }))
        .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
            let height = px(view.settings.font_size * view.settings.line_height);
            view.scroll += event.delta.pixel_delta(height).y / height;
            let lines = view.scroll.trunc() as i32;
            if lines == 0 {
                return;
            }
            view.scroll -= lines as f32;
            let button = if lines > 0 {
                Button::WheelUp
            } else {
                Button::WheelDown
            };
            if let Some((col, row, _)) = view.cell(event.position)
                && view.report(
                    Some(button),
                    Gesture::Press,
                    (col, row),
                    event.modifiers,
                    cx,
                )
            {
                for _ in 1..lines.unsigned_abs().min(32) {
                    view.report(
                        Some(button),
                        Gesture::Press,
                        (col, row),
                        event.modifiers,
                        cx,
                    );
                }
            } else {
                view.send(Command::Scroll(lines), cx);
            }
            cx.stop_propagation();
        }))
    }

    fn send_paste(&mut self, text: &str, cx: &mut Context<Self>) {
        let bracketed = self.modes.contains(TermMode::BRACKETED_PASTE);
        if let Ok(text) = String::from_utf8(keys::paste(text, bracketed))
            && !text.is_empty()
        {
            self.send(Command::Paste { text, bracketed }, cx);
        }
    }

    pub(super) fn copy(&self, cx: &mut Context<Self>) {
        let (Some(range), Some((header, cells))) = (self.pointer.range(), self.viewport.as_ref())
        else {
            return;
        };
        if let (Some(start), Some(end)) = (
            visible_index(header, range.start),
            visible_index(header, range.end),
        ) {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_text(
                cells,
                header.columns,
                start..=end,
            )));
            return;
        }
        let (reply, result) = futures::channel::oneshot::channel();
        let terminal = self.active.clone();
        let command = Command::CopySelection {
            grid_epoch: header.grid_epoch,
            start: range.start.into(),
            end: range.end.into(),
            reply,
        };
        if self.connection.send(terminal.clone(), command).is_ok() {
            cx.spawn(async move |view, cx| {
                if let Ok(result) = result.await {
                    let _ = view.update(cx, |view, cx| {
                        if view.active == terminal && view.visible {
                            match result {
                                Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                                Err(error) => {
                                    view.notice = Some(format!("{error:#}"));
                                    cx.notify();
                                }
                            }
                        }
                    });
                }
            })
            .detach();
        }
    }

    pub(super) fn select_visible(&mut self, cx: &mut Context<Self>) {
        if let Some((header, cells)) = &self.viewport
            && let Some(last) = cells.len().checked_sub(1)
        {
            self.pointer.anchor = Some(grid_point(header, 0));
            self.pointer.end = Some(grid_point(header, last));
            self.reproject();
            cx.notify();
        }
    }

    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.is_none() {
            let query = cx.new(|cx| TextInput::new(window, cx));
            let input = cx.subscribe_in(&query, window, |view, _, event, _, cx| match event {
                InputEvent::Submit => view.search(false, cx),
                InputEvent::Changed => view.clear_search(cx),
                _ => {}
            });
            self.query = Some((query, input));
        }
        let (query, _) = self.query.as_ref().unwrap();
        window.focus(&query.focus_handle(cx), cx);
        cx.notify();
    }

    fn search(&mut self, backwards: bool, cx: &mut Context<Self>) {
        if let Some((input, _)) = self.query.as_ref() {
            let query = input.read(cx).text().to_string();
            if !query.is_empty()
                && self.send(
                    Command::Search {
                        query: query.clone(),
                        backwards,
                    },
                    cx,
                )
            {
                self.search_query = Some(query);
                self.reproject();
                cx.notify();
            }
        }
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query = None;
        self.clear_search(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        if self.search_query.take().is_none() {
            return;
        }
        self.send(
            Command::Search {
                query: String::new(),
                backwards: false,
            },
            cx,
        );
        self.reproject();
        cx.notify();
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.modes.contains(TermMode::PASTE_EVENTS) {
            self.clipboard_paste_event(cx);
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let bracketed = self.modes.contains(TermMode::BRACKETED_PASTE);
            if text.len() > loomterm_daemon::protocol::MAX_FRAME {
                self.notice = Some("Paste exceeds the Terminal input limit".into());
                cx.notify();
            } else if self.settings.paste_protection && !bracketed && text.contains(['\n', '\r']) {
                self.paste = Some(text);
                cx.notify();
            } else {
                self.send_paste(&text, cx);
            }
        }
    }

    pub(super) fn shortcuts(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let command = if cfg!(target_os = "macos") {
            mods.platform
        } else {
            mods.control && mods.shift
        };
        if self.paste.is_some() && self.focus.is_focused(window) {
            if key == "enter" {
                let value = self.paste.take().unwrap();
                self.send_paste(&value, cx);
            } else if key == "escape" {
                self.paste = None;
            } else {
                return true;
            }
            cx.notify();
        } else if key == "escape" && self.query.is_some() {
            self.close_find(window, cx);
        } else if !self.focus.is_focused(window) {
            return false;
        } else if command && !mods.alt && key == "t" && self.standalone {
            self.send(Command::New, cx);
        } else if mods.shift && matches!(key, "pageup" | "pagedown") {
            let rows = self.size.map_or(24, |(_, rows, _, _)| i32::from(rows));
            self.send(
                Command::Scroll(if key == "pageup" { rows } else { -rows }),
                cx,
            );
        } else {
            return false;
        }
        cx.stop_propagation();
        true
    }

    pub(super) fn toolbar(&self, cx: &Context<Self>) -> Div {
        let button = |id, icon, key| {
            IconButton::new(id, icon)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .tooltip(text(cx, key, &[]))
        };
        let mut bar = div().flex().flex_col();
        let tabs = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                let id = tab.terminal.clone();
                let active = self.active.as_deref() == Some(id.as_str());
                let name = if active && !self.title.is_empty() {
                    self.title.clone()
                } else if tab.title.is_empty() {
                    format!("Terminal {}", index + 1)
                } else {
                    tab.title.clone()
                };
                div()
                    .id(("remote-tab", index))
                    .cursor_pointer()
                    .max_w(px(180.))
                    .truncate()
                    .px_1()
                    .border_b_1()
                    .border_color(if active { self.ink.fg } else { self.ink.bg })
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.send(Command::Select(id.clone()), cx);
                    }))
                    .child(name)
            }))
            .child(
                button("remote-new", IconName::Plus, "et.session.new").on_click(cx.listener(
                    |view, _, _, cx| {
                        view.send(Command::New, cx);
                    },
                )),
            )
            .child(
                button("remote-close", IconName::X, "dialog.close").on_click(cx.listener(
                    |view, _, _, cx| {
                        view.send(Command::Close, cx);
                    },
                )),
            )
            .child(
                button("remote-search", IconName::Search, "et.keys.find")
                    .on_click(cx.listener(|view, _, window, cx| view.open_find(window, cx))),
            );
        if self.standalone {
            bar = bar.child(tabs);
        }
        if let Some((query, _)) = self.query.as_ref() {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .key_context(crate::term::input::FIND)
                    .on_action(
                        cx.listener(|view, _: &crate::term::input::FindNewer, _, cx| {
                            view.search(true, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_w(px(320.))
                            .child(Input::new(query).size(ControlSize::Sm)),
                    )
                    .child(
                        button("remote-older", IconName::ChevronUp, "find.previous")
                            .on_click(cx.listener(|view, _, _, cx| view.search(true, cx))),
                    )
                    .child(
                        button("remote-newer", IconName::ChevronDown, "find.next")
                            .on_click(cx.listener(|view, _, _, cx| view.search(false, cx))),
                    )
                    .child(
                        button("remote-find-close", IconName::X, "dialog.close").on_click(
                            cx.listener(|view, _, window, cx| view.close_find(window, cx)),
                        ),
                    ),
            );
        }
        if self.paste.is_some() {
            bar = bar.child(
                div()
                    .child(text(cx, "et.paste.detail", &[]))
                    .child(
                        button("remote-paste-ok", IconName::Check, "et.paste.go").on_click(
                            cx.listener(|view, _, _, cx| {
                                if let Some(value) = view.paste.take() {
                                    view.send_paste(&value, cx);
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button("remote-paste-cancel", IconName::X, "et.paste.cancel").on_click(
                            cx.listener(|view, _, _, cx| {
                                view.paste = None;
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        bar
    }
}
