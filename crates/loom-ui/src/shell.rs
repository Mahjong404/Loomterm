//! Window-level input and layout. Only the pane tree changes split axis.
mod panes;
mod title;

use crate::{
    Command, ThemeTokens, WorkspaceView,
    layout::{Breakpoints, ColumnMetrics, Side},
};
use ely_gpui_component::{
    shell::ResizeBorder,
    theme::{Mode, Theme},
};
use gpui::{
    AnyElement, Context, CursorStyle, Div, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Render, StatefulInteractiveElement,
    Styled, Window, WindowAppearance, div, prelude::FluentBuilder, px, rgb, rgba,
};
use loom_protocol::Action;
use std::time::Instant;

#[derive(Default)]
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
    pub(crate) fn sidebar_width(&self) -> f32 {
        self.fitted.sidebar
    }
    pub(crate) fn show_state(&self, single_line: bool) -> bool {
        self.fitted.show_state(single_line)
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
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        Theme::set_mode_now(if dark { Mode::Dark } else { Mode::Light }, cx);
        self.theme = if dark {
            ThemeTokens::dark()
        } else {
            ThemeTokens::light()
        };
        cx.notify();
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
            || self.settings_open
            || self.security_open
            || self.shell.confirm.is_some()
            || (self.show_right && self.shell.breaks.files_overlay)
            || (self.show_sidebar && self.shell.breaks.sidebar_overlay)
    }

    fn escape(&mut self) -> bool {
        if let Some(target) = self.approval.take() {
            self.send
                .send(Command::Action(Action::AccessDeny { target }));
        } else if self.shell.confirm.is_some() {
            self.shell.confirm = None;
        } else if self.security_open {
            self.security_open = false;
        } else if self.settings_open {
            self.settings_open = false;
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
        if (event.keystroke.key == "escape" && self.escape()) || self.blocked() {
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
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
            .hover(move |s| s.bg(rgb(theme.accent_selected)))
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
                    .bg(rgb(theme.border_active))
                    .w(px(3.))
                    .h(px(34.)),
            )
    }

    fn rail(&mut self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let left = side == Side::Sidebar;
        let overlay = if left {
            self.shell.breaks.sidebar_overlay
        } else {
            self.shell.breaks.files_overlay
        };
        let width = if left {
            self.shell.fitted.sidebar
        } else {
            self.shell.fitted.files
        };
        let inner = if left {
            self.sidebar(cx)
        } else {
            self.readonly_panel(cx)
        };
        let surface = div()
            .w(px(width))
            .h_full()
            .flex_none()
            .rounded(px(11.))
            .overflow_hidden()
            .bg(rgb(self.theme.bg_surface))
            .child(inner);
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
            .when(!left, |e| e.child(self.divider(side, cx)))
            .child(surface)
            .when(left, |e| e.child(self.divider(side, cx)))
            .into_any_element()
    }

    fn surfaces(&mut self, center: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let bp = self.shell.breaks;
        let mut row = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden();
        if self.show_sidebar && !bp.sidebar_overlay {
            row = row.child(self.rail(Side::Sidebar, cx));
        }
        row = row.child(self.work_area(Breakpoints::for_width(center).vertical_split, window, cx));
        if self.show_right && !bp.files_overlay {
            row = row.child(self.rail(Side::Files, cx));
        }
        let left = self.show_sidebar && bp.sidebar_overlay;
        let right = self.show_right && bp.files_overlay;
        if left || right {
            let veil = div()
                .id("overlay-dismiss")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x10122a35))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if left {
                        view.show_sidebar = false;
                    } else {
                        view.close_panel();
                    }
                    cx.notify();
                }));
            row = row
                .child(veil)
                .child(self.rail(if left { Side::Sidebar } else { Side::Files }, cx));
        }
        row
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let area =
            (width - 12. - 2. * f32::from(window.client_inset().unwrap_or_default())).max(0.);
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
        if self.shell.was_blocked && !blocked {
            window.focus(&self.focus, cx);
        }
        self.shell.was_blocked = blocked;
        self.sync_panel();
        self.sync_focus(window, cx);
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
            .text_size(px(13.))
            .text_color(rgb(self.theme.text_primary))
            .bg(rgb(self.theme.bg_window))
            .on_key_down(cx.listener(Self::shell_key))
            .child(self.title_bar(window, cx))
            .children(self.banner(cx))
            .child(self.surfaces(center, window, cx));
        if self.show_status {
            body = body.child(self.status_bar());
        }
        if self.shell.drag.is_some() {
            // Preserve pointer capture over a panel's own occluding hitboxes.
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
        if self.settings_open {
            body = body.child(self.settings_panel(cx));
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
        ResizeBorder::new().child(body)
    }
}
