//! Window-level input, layered glass surfaces, and responsive layout.
mod panes;
mod title;

use crate::{
    Command, WorkspaceView,
    layout::{Breakpoints, ColumnMetrics, Side},
    shortcuts::match_shortcut,
    ui_tokens::{
        AnimatedToggle, RADIUS_CARD, RADIUS_CTRL, RAIL_MS, TEXT_BASE, TEXT_SM, popover_surface,
    },
};
use ely_gpui_component::shell::ResizeBorder;
use gpui::{
    AnyElement, Context, CursorStyle, Div, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Render, StatefulInteractiveElement,
    Styled, Window, WindowAppearance, div, prelude::FluentBuilder, px, rgb, rgba,
};
use loom_protocol::Action;
use std::time::{Duration, Instant};

pub(crate) struct Shell {
    requested: ColumnMetrics,
    fitted: ColumnMetrics,
    breaks: Breakpoints,
    drag: Option<(Side, f32, f32)>,
    pub(crate) zoom: Option<String>,
    hover: Option<String>,
    selected: String,
    flash: Option<Instant>,
    confirm: Option<Confirm>,
    was_blocked: bool,
    sidebar_anim: AnimatedToggle,
    right_anim: AnimatedToggle,
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            requested: Default::default(),
            fitted: Default::default(),
            breaks: Default::default(),
            drag: None,
            zoom: None,
            hover: None,
            selected: String::new(),
            flash: None,
            confirm: None,
            was_blocked: false,
            sidebar_anim: AnimatedToggle::new(true, RAIL_MS),
            right_anim: AnimatedToggle::new(false, RAIL_MS),
        }
    }
}

enum Confirm {
    Window,
    Pane {
        target: String,
        revision: u64,
    },
    Mode {
        revision: u64,
        policy: loom_core::Policy,
    },
}

impl Shell {
    pub(crate) fn narrow(&self) -> bool {
        self.breaks.sidebar_overlay
    }
    pub(crate) fn confirm_pane(&mut self, target: String, revision: u64) {
        self.confirm = Some(Confirm::Pane { target, revision });
    }

    fn drag_to(&mut self, event: &MouseMoveEvent) {
        let Some((side, start, base)) = self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let delta = f32::from(event.position.x) - start;
        match side {
            Side::Sidebar => self.requested.sidebar = base + delta,
            Side::Files => self.requested.files = base - delta,
        }
    }
}

impl WorkspaceView {
    pub(crate) fn confirm_mode(&mut self, revision: u64, policy: loom_core::Policy) {
        self.shell.confirm = Some(Confirm::Mode { revision, policy });
    }

    pub(crate) fn init_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_appearance(window, cx);
        cx.observe_window_appearance(window, Self::update_appearance)
            .detach();
        cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() {
                view.shell.drag = None;
                view.shell.flash = None;
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_visibility(window, |_, _, _, cx| cx.notify())
            .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |view, cx| view.may_close(cx))
                .unwrap_or(true)
        });
    }

    fn update_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.system_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        self.refresh_theme(window, cx);
    }

    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        let status = &self.data.status;
        if status["provider_mode"] == "local"
            && (status["active"].as_u64().unwrap_or_default() > 0
                || status["active_clients"].as_u64().unwrap_or_default() > 0)
        {
            self.shell.confirm = Some(Confirm::Window);
            cx.notify();
            return false;
        }
        true
    }

    pub(crate) fn blocked(&self) -> bool {
        self.approval.is_some()
            || self.security_open
            || self.shell.confirm.is_some()
            || (self.show_right && self.shell.breaks.files_overlay)
            || (self.show_sidebar && self.shell.breaks.sidebar_overlay)
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(target) = self.approval.take() {
            self.send
                .send(Command::Action(Action::AccessDeny { target }));
        } else if self.shell.confirm.is_some() {
            self.shell.confirm = None;
        } else if self.security_open {
            self.security_open = false;
        } else if self.shell_menu_open
            || self.filter_menu_open
            || self.tab_menu.is_some()
            || self.term_menu.is_some()
        {
            self.dismiss_popups();
        } else if self.find.open {
            self.close_find_bar(window, cx);
        } else if self.shell.zoom.is_some() {
            self.shell.zoom = None;
        } else if self.show_right {
            self.close_panel();
        } else if self.shell.breaks.sidebar_overlay && self.show_sidebar {
            self.show_sidebar = false;
        } else {
            return false;
        }
        true
    }

    fn shell_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.escape(window, cx) {
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return;
        }
        if self.blocked() {
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return;
        }
        if self.find.open {
            self.handle_find_key(event, window, cx);
            return;
        }
        if let Some(cmd) =
            match_shortcut(event, self.has_active_selection(), self.prefs.smart_ctrl_c)
        {
            self.run_shortcut(cmd, window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        self.handle_key(event, window, cx);
    }

    fn divider(&self, side: Side, cx: &Context<Self>) -> impl IntoElement {
        let left = side == Side::Sidebar;
        let width = if left {
            self.shell.fitted.sidebar
        } else {
            self.shell.fitted.files
        };
        let theme = self.theme;
        let active_drag = self.shell.drag.is_some_and(|(s, _, _)| s == side);
        div()
            .id(if left {
                "resize-sidebar"
            } else {
                "resize-files"
            })
            .h_full()
            .w(px(self.shell.fitted.gap))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .group("divider-handle")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.shell.drag = Some((side, event.position.x.into(), width));
                    cx.notify();
                }),
            )
            .child(
                div()
                    .rounded(px(2.))
                    .w(px(3.))
                    .h(px(36.))
                    .bg(rgb(theme.accent_primary))
                    .opacity(if active_drag { 0.85 } else { 0.0 })
                    .group_hover("divider-handle", |s| s.opacity(0.65)),
            )
    }

    fn rail(&mut self, side: Side, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let left = side == Side::Sidebar;
        let overlay = if left {
            self.shell.breaks.sidebar_overlay
        } else {
            self.shell.breaks.files_overlay
        };
        let target_width = if left {
            self.shell.fitted.sidebar
        } else {
            self.shell.fitted.files
        };
        let width = if overlay {
            target_width
        } else {
            (target_width * scale).max(0.0)
        };
        let glass = self.glass();
        let inner = if left {
            self.sidebar(cx)
        } else {
            self.readonly_panel(cx)
        };
        let surface = div()
            .w(px(width))
            .h_full()
            .flex_none()
            .rounded(px(RADIUS_CARD))
            .border_1()
            .border_color(glass.border_subtle(self.theme))
            .overflow_hidden()
            .opacity(scale.clamp(0.0, 1.0))
            .bg(if overlay {
                glass.bg_popover(self.theme)
            } else {
                glass.bg_rail(self.theme)
            })
            .child(div().w(px(target_width)).h_full().child(inner));
        div()
            .id(if left { "sidebar-rail" } else { "files-rail" })
            .h_full()
            .flex_none()
            .flex()
            .occlude()
            .when(overlay, |e| {
                e.absolute()
                    .top_0()
                    .when(left, |e| e.left_0())
                    .when(!left, |e| e.right_0())
                    .shadow_lg()
            })
            .when(!left && scale > 0.85, |e| e.child(self.divider(side, cx)))
            .child(surface)
            .when(left && scale > 0.85, |e| e.child(self.divider(side, cx)))
            .into_any_element()
    }

    fn surfaces(&mut self, center: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let bp = self.shell.breaks;
        let animate =
            !self.prefs.reduced_motion && !cx.reduce_motion() && window.is_window_active();
        self.shell.sidebar_anim.set(self.show_sidebar, animate);
        self.shell.right_anim.set(self.show_right, animate);
        let (left_p, left_anim) = self.shell.sidebar_anim.sample(animate);
        let (right_p, right_anim) = self.shell.right_anim.sample(animate);
        if left_anim || right_anim {
            window.request_animation_frame();
        }
        let mut row = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden();
        if !bp.sidebar_overlay && left_p > 0.01 {
            row = row.child(self.rail(Side::Sidebar, left_p, cx));
        }
        row = row.child(self.work_area(Breakpoints::for_width(center).vertical_split, window, cx));
        if !bp.files_overlay && right_p > 0.01 {
            row = row.child(self.rail(Side::Files, right_p, cx));
        }
        let left = self.show_sidebar && bp.sidebar_overlay;
        let right = self.show_right && bp.files_overlay;
        if left || right {
            let veil = div()
                .id("overlay-dismiss")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x10122a40))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if left {
                        view.show_sidebar = false;
                    } else {
                        view.close_panel();
                    }
                    cx.notify();
                }));
            row = row.child(veil).child(self.rail(
                if left { Side::Sidebar } else { Side::Files },
                1.0,
                cx,
            ));
        }
        row
    }

    fn resize_pill_view(&self, window: &mut Window) -> Option<AnyElement> {
        if self.show_status {
            return None;
        }
        let (label, started) = self.resize_pill.as_ref()?;
        let elapsed = started.elapsed();
        if elapsed > Duration::from_millis(1200) {
            return None;
        }
        let alpha = if elapsed > Duration::from_millis(900) {
            1.0 - (elapsed.as_secs_f32() - 0.9) / 0.3
        } else {
            1.0
        };
        window.request_animation_frame();
        let glass = self.glass();
        Some(
            popover_surface(self.theme, glass)
                .absolute()
                .right(px(16.))
                .bottom(px(14.))
                .px_2p5()
                .py_1()
                .rounded(px(RADIUS_CTRL))
                .text_size(px(TEXT_SM))
                .opacity(alpha.clamp(0.0, 1.0))
                .child(label.clone())
                .into_any_element(),
        )
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let area =
            (width - 16. - 2. * f32::from(window.client_inset().unwrap_or_default())).max(0.);
        let bp = Breakpoints::for_width(width);
        self.shell.breaks = bp;
        if bp.hide_sidebar(self.show_right) {
            self.show_sidebar = false;
        }
        if self.shell.selected != self.pane {
            self.shell.selected.clone_from(&self.pane);
            self.shell.flash = Some(Instant::now());
            if self.shell.hover.as_ref() != Some(&self.pane) {
                self.shell.hover = None;
            }
            if self.shell.zoom.as_ref().is_some_and(|p| p != &self.pane) {
                self.shell.zoom = None;
            }
        }
        let metrics = self.shell.requested.fitted(area);
        self.shell.fitted = metrics;
        let center = metrics.center(area, self.show_sidebar, self.show_right, bp);
        let blocked = self.blocked();
        if self.shell.was_blocked && !blocked && !self.find.open {
            window.focus(&self.focus, cx);
        }
        self.shell.was_blocked = blocked;
        self.sync_panel();
        self.sync_focus(window, cx);
        let glass = self.glass();
        let any_menu = self.shell_menu_open
            || self.filter_menu_open
            || self.tab_menu.is_some()
            || self.term_menu.is_some();
        let mut body = div()
            .id("desktop")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .px(px(6.))
            .pb(px(6.))
            .rounded(px(if window.is_maximized() { 4. } else { 16. }))
            .border_1()
            .border_color(glass.border_strong(self.theme))
            .text_size(px(TEXT_BASE))
            .text_color(rgb(self.theme.text_primary))
            .bg(glass.bg_window(self.theme))
            .on_key_down(cx.listener(Self::shell_key))
            .child(self.title_bar(window, cx))
            .children(self.banner(cx))
            .child(self.surfaces(center, window, cx));
        if self.show_status {
            body = body.child(self.status_bar());
        }
        if let Some(pill) = self.resize_pill_view(window) {
            body = body.child(pill);
        }
        if any_menu {
            body = body.child(
                div()
                    .id("popup-dismiss")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.dismiss_popups();
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|view, _, _, cx| {
                            view.dismiss_popups();
                            cx.notify();
                        }),
                    ),
            );
        }
        if self.shell_menu_open {
            body = body.child(self.shell_picker_dropdown(cx));
        }
        if self.filter_menu_open {
            body = body.child(self.filter_dropdown(cx));
        }
        if let Some(menu) = self.tab_menu.clone() {
            body = body.child(self.tab_context_menu(menu, cx));
        }
        if let Some(menu) = self.term_menu.clone() {
            body = body.child(self.terminal_context_menu(menu, window, cx));
        }
        if self.shell.drag.is_some() {
            body = body.child(
                div()
                    .id("rail-drag")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_move(cx.listener(|view, event, _, cx| {
                        view.shell.drag_to(event);
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.shell.drag = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.shell.drag = None;
                            cx.notify();
                        }),
                    ),
            );
        }
        if self.security_open {
            body = body.child(self.security_panel(cx));
        }
        if self.shell.confirm.is_some() {
            body = body.child(self.confirm_dialog(cx));
        }
        if self.approval.is_some() {
            body = body.child(self.approval_modal(cx));
        }
        ResizeBorder::new()
            .when(!glass.opaque, ResizeBorder::glass)
            .child(body)
    }
}
