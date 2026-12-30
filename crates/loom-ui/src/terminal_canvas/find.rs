//! Floating Ctrl+Shift+F / Cmd+F terminal find bar inside the active pane.
//! Uses Ely's `TextInput` for full Chinese IME, selection, and paste support,
//! and displays `2048+` when search hits reach the projection cap.
use crate::{
    Command, WorkspaceView,
    i18n::Key,
    theme::with_alpha,
    ui_tokens::{RADIUS_BADGE, RADIUS_CTRL, TEXT_MD, TEXT_SM, popover_surface},
};
use ely_gpui_component::{
    forms::TextInput,
    primitives::{Icon, IconName},
    theme::IconSize,
};
use gpui::{
    AnyElement, AppContext, Context, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, StatefulInteractiveElement, Styled, Window, div, linear_color_stop,
    linear_gradient, prelude::FluentBuilder, px, rgb,
};
use std::time::Instant;

const SEARCH_CAP: usize = 2048;

pub(super) fn find_step_delta(key: &str, shift: bool, ctrl_or_cmd: bool) -> Option<isize> {
    (key.eq_ignore_ascii_case("enter") && !ctrl_or_cmd).then_some(if shift { -1 } else { 1 })
}

impl WorkspaceView {
    pub(crate) fn open_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.open {
            self.find.opened_at = Some(Instant::now());
        }
        self.find.open = true;
        self.find.target = self.active_target();
        self.find.index = 0;
        let initial = self.find.query.clone();
        let placeholder = self.tr(Key::FindPlaceholder);
        if self.find.input.is_none() {
            let ti = cx.new(|cx| {
                let mut input = TextInput::new(window, cx).placeholder(placeholder);
                if !initial.is_empty() {
                    input.set_text(initial, cx);
                }
                input
            });
            cx.observe(&ti, |v, state, cx| {
                let next = state.read(cx).text().to_owned();
                if v.find.open && v.find.query != next {
                    v.find.query = next;
                    v.find.index = 0;
                    v.dispatch_search();
                    cx.notify();
                }
            })
            .detach();
            self.find.input = Some(ti);
        }
        if let Some(ti) = &self.find.input {
            let fh = ti.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
        }
        if !self.find.query.is_empty() {
            self.dispatch_search();
        }
        cx.notify();
    }

    pub(crate) fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let old_target = self.find.target.take().or_else(|| self.active_target());
        self.find.open = false;
        self.find.opened_at = None;
        self.find.index = 0;
        if let Some(target) = old_target {
            std::sync::Arc::make_mut(&mut self.data)
                .search
                .remove(&target);
            self.send.send(Command::Search {
                target,
                query: String::new(),
                case_sensitive: self.find.case_sensitive,
                index: None,
            });
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn dispatch_search(&self) {
        let Some(target) = self.find.target.clone() else {
            return;
        };
        let index = (!self.find.query.is_empty()).then_some(self.find.index);
        self.send.send(Command::Search {
            target,
            query: self.find.query.clone(),
            case_sensitive: self.find.case_sensitive,
            index,
        });
    }

    fn step_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self
            .find
            .target
            .as_ref()
            .and_then(|t| self.data.search.get(t))
            .map_or(0, |r| r.total);
        if total == 0 {
            return;
        }
        self.find.index = (self.find.index as isize + delta).rem_euclid(total as isize) as usize;
        self.dispatch_search();
        cx.notify();
    }

    pub(crate) fn handle_find_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &event.keystroke;
        let m = k.modifiers;
        let key = k.key.to_ascii_lowercase();
        if (m.control || m.platform) && key == "f" {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if let Some(delta) = find_step_delta(&key, m.shift, m.control || m.platform) {
            self.step_search(delta, cx);
            cx.stop_propagation();
            window.prevent_default();
        }
    }

    pub(crate) fn find_bar_overlay(
        &self,
        morph_p: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let Some(input_entity) = self.find.input.clone() else {
            return div().into_any_element();
        };
        let input_focused = input_entity.read(cx).focus_handle(cx).is_focused(window);
        // Smooth interruptible cross-fade driven by `shell.find_morph` so blur/refocus never resets opacity.
        let p = morph_p.clamp(0.0, 1.0);
        let bar_opacity = p;
        let bar_top = 10.0 - 4.0 * (1.0 - p);
        let input_bg = if t.is_dark {
            with_alpha(t.bg_terminal, 0.92)
        } else {
            rgb(t.bg_terminal)
        };
        let fade_opaque = with_alpha(t.bg_terminal, 0.96);
        let fade_clear = with_alpha(t.bg_terminal, 0.0);
        let input_box =
            div()
                .relative()
                .w(px(184.))
                .h(px(26.))
                .px(px(7.))
                .flex()
                .items_center()
                .rounded(px(RADIUS_CTRL - 2.))
                .border_1()
                .border_color(if input_focused {
                    rgb(t.accent_primary)
                } else {
                    glass.border_strong(t)
                })
                .bg(input_bg)
                .overflow_hidden()
                .text_size(px(TEXT_MD))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .child(input_entity),
                )
                // Find-bar-only subtle left/right edge fade masks for long scrolled queries.
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(12.))
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(fade_opaque, 0.0),
                            linear_color_stop(fade_clear, 1.0),
                        )),
                )
                .child(div().absolute().right_0().top_0().bottom_0().w(px(12.)).bg(
                    linear_gradient(
                        270.,
                        linear_color_stop(fade_opaque, 0.0),
                        linear_color_stop(fade_clear, 1.0),
                    ),
                ));
        let result = self
            .find
            .target
            .as_ref()
            .filter(|_| !self.find.query.is_empty())
            .and_then(|id| {
                let res = self.data.search.get(id)?;
                let frame = self.data.frames.get(id)?;
                if res.total > 0
                    && res.match_offset.is_some()
                    && res.match_offset != Some(frame.grid.offset)
                {
                    return Some((res, true));
                }
                Some((res, false))
            });
        let count_text = match result {
            Some((r, true)) if r.total >= SEARCH_CAP => {
                format!("{}/2048+", r.current.unwrap_or(0) + 1)
            }
            Some((r, true)) => format!("{}/{}", r.current.unwrap_or(0) + 1, r.total),
            Some((r, false)) if r.total >= SEARCH_CAP => {
                format!("{}/2048+", r.current.unwrap_or(0) + 1)
            }
            Some((r, false)) if r.total > 0 => {
                format!("{}/{}", r.current.unwrap_or(0) + 1, r.total)
            }
            _ => self.tr(Key::NoMatches).to_owned(),
        };
        popover_surface(t, glass)
            .id("find-bar-overlay")
            .occlude()
            .absolute()
            .top(px(bar_top))
            .right(px(14.))
            .opacity(bar_opacity)
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .text_size(px(TEXT_MD))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                let m = e.keystroke.modifiers;
                if let Some(delta) =
                    find_step_delta(&e.keystroke.key, m.shift, m.control || m.platform)
                {
                    v.step_search(delta, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                }
            }))
            .child(input_box)
            .child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(t.text_secondary))
                    .child(count_text),
            )
            .child(
                div()
                    .id("find-case")
                    .cursor_pointer()
                    .px_1p5()
                    .py(px(2.))
                    .rounded(px(RADIUS_BADGE))
                    .text_size(px(TEXT_SM))
                    .when(self.find.case_sensitive, |d| {
                        d.bg(glass.selected_fill(t))
                            .text_color(rgb(t.accent_primary))
                    })
                    .hover(move |s| s.bg(glass.hover_overlay(t)))
                    .child(self.tr(Key::CaseSensitive))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.find.case_sensitive = !v.find.case_sensitive;
                        v.find.index = 0;
                        v.dispatch_search();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("find-prev")
                    .cursor_pointer()
                    .size(px(22.))
                    .rounded(px(RADIUS_BADGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(glass.hover_overlay(t)))
                    .child(Icon::new(IconName::ChevronUp).size(IconSize::Xs))
                    .on_click(cx.listener(|v, _, _, cx| v.step_search(-1, cx))),
            )
            .child(
                div()
                    .id("find-next")
                    .cursor_pointer()
                    .size(px(22.))
                    .rounded(px(RADIUS_BADGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(glass.hover_overlay(t)))
                    .child(Icon::new(IconName::ChevronDown).size(IconSize::Xs))
                    .on_click(cx.listener(|v, _, _, cx| v.step_search(1, cx))),
            )
            .child(
                div()
                    .id("find-close")
                    .cursor_pointer()
                    .size(px(22.))
                    .rounded(px(RADIUS_BADGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(glass.hover_overlay(t)))
                    .child(Icon::new(IconName::X).size(IconSize::Xs))
                    .on_click(cx.listener(|v, _, window, cx| v.close_find_bar(window, cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_step_delta_maps_enter_and_shift_enter() {
        assert_eq!(find_step_delta("enter", false, false), Some(1));
        assert_eq!(find_step_delta("Enter", true, false), Some(-1));
        assert_eq!(find_step_delta("enter", false, true), None);
        assert_eq!(find_step_delta("escape", false, false), None);
    }
}
