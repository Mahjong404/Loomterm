//! Window-level input, layered glass surfaces, and responsive layout.
pub(crate) mod panes;
mod title;

use crate::{
    Command, WorkspaceView,
    layout::{Breakpoints, ColumnMetrics, Side},
    shortcuts::match_shortcut,
    ui_tokens::{
        AnimatedToggle, POPOVER_MS, RADIUS_CARD, RADIUS_CTRL, RAIL_MS, TEXT_BASE, TEXT_SM,
        popover_surface,
    },
};
use ely_gpui_component::shell::ResizeBorder;
use gpui::{
    AnyElement, Context, CursorStyle, Div, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, WindowAppearance, div, prelude::FluentBuilder, px,
    rgb, rgba,
};
use loom_protocol::Action;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// Stable key for a split node: `(tab_id, axis_is_vertical, first_leftmost_pane, second_leftmost_pane)`.
/// Immune to sibling splits and subtree promotion when another pane closes.
pub(crate) type SplitKey = (String, bool, String, String);
type SplitDrag = (SplitKey, loom_core::Axis, f32, f32, f32);

#[derive(Clone, Debug)]
pub(crate) struct PendingSplit {
    pub tab_id: String,
    pub parent_pane_id: String,
    pub known_panes: BTreeSet<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct ZoomAnim {
    pub pane: String,
    pub expanding: bool,
    pub started: Instant,
    pub duration_ms: u64,
}

impl ZoomAnim {
    /// Returns `(current_progress, still_running)` in `0.0..=1.0`.
    pub(crate) fn sample(&self, animated: bool) -> (f32, bool) {
        if !animated {
            return (if self.expanding { 1.0 } else { 0.0 }, false);
        }
        let t = (self.started.elapsed().as_secs_f32() * 1000.0 / self.duration_ms.max(1) as f32)
            .clamp(0.0, 1.0);
        let eased = crate::ui_tokens::ease_out_cubic(t);
        let p = if self.expanding { eased } else { 1.0 - eased };
        (p, t < 1.0)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SplitAnim {
    pub started: Instant,
    pub from: f32,
    pub to: f32,
    pub duration_ms: u64,
}

impl SplitAnim {
    pub(crate) fn sample(&self, animated: bool) -> (f32, bool) {
        if !animated {
            return (self.to, false);
        }
        let t = (self.started.elapsed().as_secs_f32() * 1000.0 / self.duration_ms.max(1) as f32)
            .clamp(0.0, 1.0);
        let eased = crate::ui_tokens::ease_out_cubic(t);
        (self.from + (self.to - self.from) * eased, t < 1.0)
    }
}

pub(crate) struct Shell {
    requested: ColumnMetrics,
    fitted: ColumnMetrics,
    breaks: Breakpoints,
    drag: Option<(Side, f32, f32)>,
    split_ratios: BTreeMap<SplitKey, f32>,
    split_spans: BTreeMap<SplitKey, f32>,
    split_drag: Option<SplitDrag>,
    pub(crate) zoom: Option<String>,
    pub(crate) zoom_anim: Option<ZoomAnim>,
    pub(crate) split_anims: BTreeMap<SplitKey, SplitAnim>,
    pub(crate) pending_split: Option<PendingSplit>,
    pub(crate) filter_btn_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    pub(crate) shell_btn_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    hover: Option<String>,
    selected: String,
    flash: Option<Instant>,
    pub(crate) toast: Option<(String, Instant)>,
    pill_wake_for: Option<Instant>,
    confirm: Option<Confirm>,
    was_blocked: bool,
    sidebar_anim: AnimatedToggle,
    right_anim: AnimatedToggle,
    status_anim: AnimatedToggle,
    find_morph: AnimatedToggle,
    status_anim_running: bool,
    was_resize_deferred: bool,
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            requested: Default::default(),
            fitted: Default::default(),
            breaks: Default::default(),
            drag: None,
            split_ratios: BTreeMap::new(),
            split_spans: BTreeMap::new(),
            split_drag: None,
            zoom: None,
            zoom_anim: None,
            split_anims: BTreeMap::new(),
            pending_split: None,
            filter_btn_bounds: None,
            shell_btn_bounds: None,
            hover: None,
            selected: String::new(),
            flash: None,
            toast: None,
            pill_wake_for: None,
            confirm: None,
            was_blocked: false,
            sidebar_anim: AnimatedToggle::new(true, RAIL_MS),
            right_anim: AnimatedToggle::new(false, RAIL_MS),
            status_anim: AnimatedToggle::new(false, RAIL_MS),
            find_morph: AnimatedToggle::new(false, POPOVER_MS),
            status_anim_running: false,
            was_resize_deferred: false,
        }
    }
}

enum Confirm {
    Window,
    Pane {
        target: String,
        revision: u64,
        title: String,
        cwd: String,
    },
}

impl Shell {
    pub(crate) fn resize_deferred(&self) -> bool {
        self.status_anim_running
            || self.split_drag.is_some()
            || !self.split_anims.is_empty()
            || self.zoom_anim.is_some()
    }
    pub(crate) fn narrow(&self) -> bool {
        self.breaks.sidebar_overlay
    }
    pub(crate) fn confirm_pane_named(
        &mut self,
        target: String,
        revision: u64,
        title: String,
        cwd: String,
    ) {
        self.confirm = Some(Confirm::Pane {
            target,
            revision,
            title,
            cwd,
        });
    }

    pub(crate) fn start_zoom(&mut self, pane: Option<String>, animated: bool) {
        match pane {
            Some(target) => {
                self.zoom = Some(target.clone());
                self.zoom_anim = animated.then(|| ZoomAnim {
                    pane: target,
                    expanding: true,
                    started: Instant::now(),
                    duration_ms: 180,
                });
            }
            None => {
                let prev = self.zoom.clone();
                if animated && let Some(pane) = prev {
                    self.zoom_anim = Some(ZoomAnim {
                        pane,
                        expanding: false,
                        started: Instant::now(),
                        duration_ms: 180,
                    });
                } else {
                    self.zoom = None;
                    self.zoom_anim = None;
                }
            }
        }
    }

    pub(crate) fn record_new_split(&mut self, key: SplitKey, from: f32, to: f32) {
        self.split_anims.insert(
            key,
            SplitAnim {
                started: Instant::now(),
                from,
                to,
                duration_ms: 200,
            },
        );
    }

    pub(crate) fn prune_tabs(&mut self, tabs: &[loom_core::Tab]) {
        let live_keys = panes::collect_split_keys(tabs);
        self.split_ratios.retain(|k, _| live_keys.contains(k));
        self.split_spans.retain(|k, _| live_keys.contains(k));
        self.split_anims.retain(|k, _| live_keys.contains(k));
        if self
            .pending_split
            .as_ref()
            .is_some_and(|p| !tabs.iter().any(|t| t.id == p.tab_id))
        {
            self.pending_split = None;
        }
    }

    pub(crate) fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    pub(crate) fn clear_drags(&mut self) {
        self.drag = None;
        self.split_drag = None;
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
    pub(crate) fn init_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::apply_window_chrome(window);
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
        // Intercept Enter / Shift+Enter BEFORE GPUI dispatches TextInput's keybindings
        // (which run ahead of capture_key_down and swallow enter/shift-enter).
        let main_window_id = window.window_handle().window_id();
        let find_view = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != main_window_id {
                return;
            }
            let m = event.keystroke.modifiers;
            let Some(delta) = crate::terminal_canvas::find_step_delta(
                &event.keystroke.key,
                m.shift,
                m.control || m.platform,
            ) else {
                return;
            };
            let handled = find_view
                .update(cx, |v, cx| {
                    if !v.find.open {
                        return false;
                    }
                    let focused = v
                        .find
                        .input
                        .as_ref()
                        .is_some_and(|ti| ti.read(cx).focus_handle(cx).is_focused(window));
                    if !focused {
                        return false;
                    }
                    v.step_search(delta, cx);
                    true
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        })
        .detach();
        // Window-wide mouse move/up tracking for ELYTerminal-style selection edge auto-scroll.
        let drag_move_view = cx.weak_entity();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != gpui::DispatchPhase::Bubble {
                return;
            }
            let _ = drag_move_view.update(cx, |v, cx| {
                if !v.ime.dragging_selection {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left) {
                    v.update_selection_drag(event.position, cx);
                } else {
                    v.finish_selection_drag(cx);
                }
            });
        });
        let drag_up_view = cx.weak_entity();
        window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
            if phase != gpui::DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let _ = drag_up_view.update(cx, |v, cx| v.finish_selection_drag(cx));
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
            || self.filter_menu.open
            || self.tab_menu.is_some()
            || self.term_menu.is_some()
            || self.file_menu.is_some()
        {
            self.dismiss_popups();
        } else if self.find.open {
            self.close_find_bar(window, cx);
        } else if self.shell.zoom.is_some() {
            let animated =
                !self.prefs.reduced_motion && !cx.reduce_motion() && window.is_window_active();
            self.shell.start_zoom(None, animated);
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
        if self.blocked() || self.popup_open() {
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return;
        }
        if self.find_input_focused(window, cx) {
            self.handle_find_key(event, window, cx);
            return;
        }
        // If smart Ctrl+C hits a stale selection, clear it and consume this single press
        // instead of silently degrading into an interrupt signal.
        if self.prefs.smart_ctrl_c
            && !cfg!(target_os = "macos")
            && event.keystroke.modifiers.control
            && !event.keystroke.modifiers.shift
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform
            && event.keystroke.key.eq_ignore_ascii_case("c")
            && self.consume_stale_selection(cx)
        {
            cx.stop_propagation();
            window.prevent_default();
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

    fn resize_pill_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (label, started, is_toast) = if let Some((msg, t)) = self.shell.toast.as_ref() {
            if t.elapsed() <= Duration::from_millis(2800) {
                (msg.clone(), *t, true)
            } else if !self.show_status {
                let (m, s) = self.resize_pill.as_ref()?;
                (m.clone(), *s, false)
            } else {
                return None;
            }
        } else if !self.show_status {
            let (m, s) = self.resize_pill.as_ref()?;
            (m.clone(), *s, false)
        } else {
            return None;
        };
        let elapsed_s = started.elapsed().as_secs_f32();
        let total = if is_toast { 2.8 } else { 1.2 };
        let fade_start = total - 0.3;
        if elapsed_s > total {
            return None;
        }
        let alpha = if elapsed_s > fade_start {
            window.request_animation_frame();
            1.0 - (elapsed_s - fade_start) / 0.3
        } else {
            // Avoid continuous per-frame polling during the solid display phase.
            if self.shell.pill_wake_for != Some(started) {
                self.shell.pill_wake_for = Some(started);
                let wait = Duration::from_secs_f32((fade_start - elapsed_s).max(0.01));
                let entity = cx.weak_entity();
                cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = entity.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            1.0
        };
        let glass = self.glass();
        Some(
            popover_surface(self.theme, glass)
                .absolute()
                .right(px(16.))
                .bottom(px(if is_toast && self.show_status {
                    34.
                } else {
                    14.
                }))
                .px_2p5()
                .py_1()
                .rounded(px(RADIUS_CTRL))
                .text_size(px(TEXT_SM))
                .when(is_toast, |d| d.text_color(rgb(self.theme.state_blocked)))
                .opacity(alpha.clamp(0.0, 1.0))
                .child(label)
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
                self.shell.zoom_anim = None;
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
            || self.filter_menu.open
            || self.tab_menu.is_some()
            || self.term_menu.is_some()
            || self.file_menu.is_some();
        let animate_status =
            !self.prefs.reduced_motion && !cx.reduce_motion() && window.is_window_active();
        if let Some(za) = self.shell.zoom_anim.clone() {
            let (p, running) = za.sample(animate_status);
            if running {
                window.request_animation_frame();
            } else {
                if !za.expanding && self.shell.zoom.as_deref() == Some(za.pane.as_str()) {
                    self.shell.zoom = None;
                }
                self.shell.zoom_anim = None;
                let _ = p;
            }
        }
        self.shell.find_morph.set(self.find.open, animate_status);
        let (_, find_running) = self.shell.find_morph.sample(animate_status);
        if find_running {
            window.request_animation_frame();
        }
        self.shell.status_anim.set(self.show_status, animate_status);
        let (status_p, status_running) = self.shell.status_anim.sample(animate_status);
        let was_status_running = self.shell.status_anim_running;
        self.shell.status_anim_running = status_running;
        // Request one extra settled frame when the slide finishes so deferred PTY resize flushes.
        if status_running || was_status_running {
            window.request_animation_frame();
        }
        let surfaces = self.surfaces(center, window, cx);
        let deferred = self.shell.resize_deferred();
        let was_deferred = self.shell.was_resize_deferred;
        self.shell.was_resize_deferred = deferred;
        // Request one settled frame after drag/animation finishes so final PTY resize flushes.
        if was_deferred && !deferred {
            window.request_animation_frame();
        }
        let mut body = div()
            .id("desktop")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(if window.is_maximized() {
                0.
            } else if cfg!(target_os = "windows") {
                8.
            } else {
                16.
            }))
            .when(!cfg!(target_os = "windows"), |d| {
                d.border_1().border_color(glass.border_strong(self.theme))
            })
            .text_size(px(TEXT_BASE))
            .text_color(rgb(self.theme.text_primary))
            .bg(glass.bg_window(self.theme))
            .on_key_down(cx.listener(Self::shell_key))
            .child(self.title_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(6.))
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .children(self.banner(cx))
                    .child(surfaces)
                    .when(status_p > 0.01, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .overflow_hidden()
                                .h(px(26.0 * status_p))
                                .opacity(status_p.clamp(0.0, 1.0))
                                .child(div().w_full().h(px(26.0)).child(self.status_bar())),
                        )
                    }),
            );
        if let Some(pill) = self.resize_pill_view(window, cx) {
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
            body = body.child(self.shell_picker_dropdown(window, cx));
        }
        if self.filter_menu.open {
            body = body.child(self.filter_dropdown(window, cx));
        }
        if let Some(menu) = self.tab_menu.clone() {
            body = body.child(self.tab_context_menu(menu, window, cx));
        }
        if let Some(menu) = self.term_menu.clone() {
            body = body.child(self.terminal_context_menu(menu, window, cx));
        }
        if let Some(menu) = self.file_menu.clone() {
            body = body.child(self.file_context_menu(menu, window, cx));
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
        if self.shell.split_drag.is_some() {
            let cursor = match self.shell.split_drag.as_ref().map(|d| d.1) {
                Some(loom_core::Axis::Vertical) => CursorStyle::ResizeUpDown,
                _ => CursorStyle::ResizeLeftRight,
            };
            body = body.child(
                div()
                    .id("split-ratio-drag")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .cursor(cursor)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                        let Some((key, axis, start_pos, start_ratio, span)) =
                            view.shell.split_drag.clone()
                        else {
                            return;
                        };
                        if event.pressed_button != Some(MouseButton::Left) {
                            view.shell.split_drag = None;
                            return;
                        }
                        let cur = if axis == loom_core::Axis::Vertical {
                            f32::from(event.position.y)
                        } else {
                            f32::from(event.position.x)
                        };
                        let delta = (cur - start_pos) / span.max(120.0);
                        let next = (start_ratio + delta).clamp(0.15, 0.85);
                        view.shell.split_ratios.insert(key, next);
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.shell.split_drag = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.shell.split_drag = None;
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
