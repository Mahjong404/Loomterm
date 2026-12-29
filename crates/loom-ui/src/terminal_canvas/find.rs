//! Floating Ctrl+Shift+F / Cmd+F terminal find bar inside the active pane.
//! Consumes keystrokes strictly while open so nothing leaks into the shell.
use crate::{
    Command, WorkspaceView,
    i18n::Key,
    ui_tokens::{POPOVER_MS, RADIUS_BADGE, TEXT_MD, TEXT_SM, popover_surface, spring_soft},
};
use ely_gpui_component::{
    primitives::{Icon, IconName},
    theme::IconSize,
};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, rgb,
};
use std::time::Duration;

impl WorkspaceView {
    pub(crate) fn open_find_bar(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = true;
        self.find.target = self.active_target();
        self.find.index = 0;
        if !self.find.query.is_empty() {
            self.dispatch_search();
        }
        cx.notify();
    }

    pub(crate) fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.target = None;
        if let Some(target) = self.active_target() {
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
        let Some(target) = self.find.target.clone().or_else(|| self.active_target()) else {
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
            .active_target()
            .and_then(|t| self.data.search.get(&t))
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
        match key.as_str() {
            "enter" => {
                self.step_search(if m.shift { -1 } else { 1 }, cx);
            }
            "backspace" => {
                self.find.query.pop();
                self.find.index = 0;
                self.dispatch_search();
                cx.notify();
            }
            _ => {
                if !m.control && !m.alt && !m.platform {
                    if let Some(ch) = k.key_char.as_deref() {
                        if !ch.chars().any(char::is_control) {
                            self.find.query.push_str(ch);
                            self.find.index = 0;
                            self.dispatch_search();
                            cx.notify();
                        }
                    } else if key.chars().count() == 1 {
                        self.find.query.push_str(&key);
                        self.find.index = 0;
                        self.dispatch_search();
                        cx.notify();
                    }
                }
            }
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    pub(crate) fn find_bar_overlay(&self, cx: &Context<Self>) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let result = self
            .active_target()
            .and_then(|id| self.data.search.get(&id));
        let count_text = match result {
            Some(r) if r.total > 0 => {
                format!("{}/{}", r.current.unwrap_or(0) + 1, r.total)
            }
            _ => self.tr(Key::NoMatches).to_owned(),
        };
        let query_empty = self.find.query.is_empty();
        let display = if query_empty {
            self.tr(Key::FindPlaceholder).to_owned()
        } else {
            self.find.query.clone()
        };
        popover_surface(t, glass)
            .id("find-bar-overlay")
            .occlude()
            .absolute()
            .top(px(10.))
            .right(px(14.))
            .flex()
            .items_center()
            .gap_1()
            .px_2p5()
            .py_1p5()
            .text_size(px(TEXT_MD))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(150.))
                    .truncate()
                    .text_color(rgb(if query_empty {
                        t.text_secondary
                    } else {
                        t.text_primary
                    }))
                    .child(display),
            )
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
            .with_animation(
                "find-bar-enter",
                Animation::new(Duration::from_millis(POPOVER_MS)),
                |d, t| {
                    let s = spring_soft(t);
                    d.opacity(t.clamp(0.0, 1.0)).top(px(10. - 8. * (1. - s)))
                },
            )
            .into_any_element()
    }
}
