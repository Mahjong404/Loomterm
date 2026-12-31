use super::*;
use crate::{
    terminal_canvas::terminal_canvas,
    theme::{MotionTokens, PaneHeaderMode},
    workspace::{TermMenu, panes, terminal},
};
use ely_gpui_component::{
    primitives::{Icon, IconName, Tooltip},
    theme::IconSize,
};
use loom_core::{Axis, Pane, SplitLayout};
use std::time::Duration;

fn should_show_floating_pill(mode: PaneHeaderMode, is_multi: bool, is_zoomed: bool) -> bool {
    match mode {
        PaneHeaderMode::Always | PaneHeaderMode::FloatingPill => true,
        PaneHeaderMode::Auto => is_multi || is_zoomed,
        PaneHeaderMode::Off => is_zoomed,
    }
}

fn tree_contains(tree: &SplitLayout, pane_id: &str) -> bool {
    match tree {
        SplitLayout::Leaf(p) => p.id == pane_id,
        SplitLayout::Split { first, second, .. } => {
            tree_contains(first, pane_id) || tree_contains(second, pane_id)
        }
    }
}

fn leftmost_leaf_id(tree: &SplitLayout) -> &str {
    match tree {
        SplitLayout::Leaf(p) => p.id.as_str(),
        SplitLayout::Split { first, .. } => leftmost_leaf_id(first),
    }
}

pub(super) fn split_node_key(
    tab_id: &str,
    axis: Axis,
    first: &SplitLayout,
    second: &SplitLayout,
) -> SplitKey {
    (
        tab_id.to_owned(),
        axis == Axis::Vertical,
        leftmost_leaf_id(first).to_owned(),
        leftmost_leaf_id(second).to_owned(),
    )
}

pub(super) fn collect_split_keys(tabs: &[loom_core::Tab]) -> BTreeSet<SplitKey> {
    fn visit(tab_id: &str, tree: &SplitLayout, out: &mut BTreeSet<SplitKey>) {
        if let SplitLayout::Split {
            axis,
            first,
            second,
        } = tree
        {
            out.insert(split_node_key(tab_id, *axis, first, second));
            visit(tab_id, first, out);
            visit(tab_id, second, out);
        }
    }
    let mut out = BTreeSet::new();
    for tab in tabs {
        visit(&tab.id, &tab.layout, &mut out);
    }
    out
}

/// Resolves a pending split only after the newly created pane actually appears
/// in `tab.layout`, returning `(new_split_key, starting_ratio)`.
fn resolve_pending_split(tab: &loom_core::Tab, pending: &PendingSplit) -> Option<(SplitKey, f32)> {
    if tab.id != pending.tab_id {
        return None;
    }
    let new_pane = panes(tab)
        .into_iter()
        .find(|p| !pending.known_panes.contains(&p.id))?;
    fn find_split(
        tab_id: &str,
        tree: &SplitLayout,
        parent_id: &str,
        new_id: &str,
    ) -> Option<(SplitKey, f32)> {
        let SplitLayout::Split {
            axis,
            first,
            second,
        } = tree
        else {
            return None;
        };
        let is_pair = |a: &SplitLayout, b: &SplitLayout, id_a: &str, id_b: &str| {
            matches!(a, SplitLayout::Leaf(l) if l.id == id_a)
                && matches!(b, SplitLayout::Leaf(l) if l.id == id_b)
        };
        if is_pair(first, second, parent_id, new_id) {
            return Some((split_node_key(tab_id, *axis, first, second), 1.0));
        }
        if is_pair(first, second, new_id, parent_id) {
            return Some((split_node_key(tab_id, *axis, first, second), 0.0));
        }
        find_split(tab_id, first, parent_id, new_id)
            .or_else(|| find_split(tab_id, second, parent_id, new_id))
    }
    find_split(&tab.id, &tab.layout, &pending.parent_pane_id, &new_pane.id)
}

pub(crate) fn interpolate_zoom_ratio(
    base_ratio: f32,
    target_in_first: bool,
    zoom_progress: f32,
) -> f32 {
    let dest = if target_in_first { 1.0 } else { 0.0 };
    (base_ratio + (dest - base_ratio) * zoom_progress.clamp(0.0, 1.0)).clamp(0.01, 0.99)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ControlOwner {
    /// Pure desktop terminal with no Agent/CLI trust, approval, or non-shell session.
    LocalOnly,
    /// Desktop currently holds control while an Agent/CLI is attached or authorized.
    UserLocked,
    /// An external Agent/CLI principal actively holds input control.
    Agent { label: String },
    /// Explicitly handed over; waiting for an Agent/CLI principal to attach.
    WaitingForAgent,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ControlSummary {
    pub owner: ControlOwner,
    /// Exact `access.trusts[].id` whose `origin_terminal_id` matches `control.holder`.
    pub revoke_trust_id: Option<String>,
}

fn detect_agent_name(haystack: &str) -> Option<&'static str> {
    let lower = haystack.to_ascii_lowercase();
    for (needle, label) in [
        ("codex", "Codex"),
        ("claude", "Claude"),
        ("gemini", "Gemini"),
        ("opencode", "OpenCode"),
        ("aider", "Aider"),
    ] {
        if lower.contains(needle) {
            return Some(label);
        }
    }
    None
}

pub(crate) fn resolve_control_summary(
    target: &str,
    meta: &serde_json::Value,
    access: &serde_json::Value,
    agents: &[loom_core::AgentStateRecord],
) -> ControlSummary {
    let ctrl = &meta["control"];
    let holder = ctrl["holder"].as_str().filter(|h| !h.is_empty());
    let handed_back = ctrl["handed_back"] == true;
    let agent_hint = holder
        .and_then(detect_agent_name)
        .or_else(|| meta["title"].as_str().and_then(detect_agent_name))
        .or_else(|| {
            agents
                .iter()
                .filter(|r| r.terminal_id == target)
                .find_map(|r| {
                    r.task_id
                        .as_deref()
                        .and_then(detect_agent_name)
                        .or_else(|| r.reason.as_deref().and_then(detect_agent_name))
                })
        });
    if let Some(h) = holder
        && h != "owner"
    {
        let revoke_trust_id = access["trusts"].as_array().and_then(|arr| {
            arr.iter()
                .find(|t| t["origin_terminal_id"].as_str() == Some(h))
                .and_then(|t| t["id"].as_str())
                .map(str::to_owned)
        });
        return ControlSummary {
            owner: ControlOwner::Agent {
                label: agent_hint.unwrap_or("Agent").to_owned(),
            },
            revoke_trust_id,
        };
    }
    if handed_back {
        return ControlSummary {
            owner: ControlOwner::WaitingForAgent,
            revoke_trust_id: None,
        };
    }
    let has_trust = access["trusts"]
        .as_array()
        .is_some_and(|arr| !arr.is_empty());
    let has_approval = access["approvals"].as_array().is_some_and(|arr| {
        arr.iter()
            .any(|a| a["terminal_id"].as_str() == Some(target) && a["decision"] == "pending")
    });
    let has_agent_session = agents
        .iter()
        .any(|r| r.terminal_id == target && r.source != loom_core::StateSource::L3Shell);
    if has_trust || has_approval || has_agent_session {
        return ControlSummary {
            owner: ControlOwner::UserLocked,
            revoke_trust_id: None,
        };
    }
    ControlSummary {
        owner: ControlOwner::LocalOnly,
        revoke_trust_id: None,
    }
}

/// Generates evenly ordered perimeter points tracing a rounded rectangle clockwise,
/// used to stroke a seamless flowing rainbow border inside a `12px` rounded pane.
pub(crate) fn rounded_rect_perimeter_points(
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    radius: f32,
    corner_steps: usize,
) -> Vec<(f32, f32)> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let r = radius.min(width * 0.5).min(height * 0.5).max(0.0);
    let steps = corner_steps.max(2);
    let right = left + width;
    let bottom = top + height;
    let mut pts = Vec::with_capacity((steps + 1) * 4 + 4 * 4);
    let push_edge = |out: &mut Vec<(f32, f32)>, (x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
        for i in 0..4 {
            let t = i as f32 / 4.0;
            out.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
        }
    };
    let push_arc = |out: &mut Vec<(f32, f32)>, cx: f32, cy: f32, start: f32| {
        for i in 0..=steps {
            let a = start + FRAC_PI_2 * (i as f32 / steps as f32);
            out.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    };
    push_edge(&mut pts, (left + r, top), (right - r, top));
    push_arc(&mut pts, right - r, top + r, -FRAC_PI_2);
    push_edge(&mut pts, (right, top + r), (right, bottom - r));
    push_arc(&mut pts, right - r, bottom - r, 0.0);
    push_edge(&mut pts, (right - r, bottom), (left + r, bottom));
    push_arc(&mut pts, left + r, bottom - r, FRAC_PI_2);
    push_edge(&mut pts, (left, bottom - r), (left, top + r));
    push_arc(&mut pts, left + r, top + r, PI);
    pts
}

fn rainbow_agent_border(is_dark: bool, animating: bool, started: Instant) -> AnyElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let active = animating && !cx.reduce_motion();
            let phase = if active {
                window.request_animation_frame();
                (started.elapsed().as_secs_f32() * 0.28) % 1.0
            } else {
                0.0
            };
            let w = (f32::from(bounds.size.width) - 2.0).max(2.0);
            let h = (f32::from(bounds.size.height) - 2.0).max(2.0);
            let pts = rounded_rect_perimeter_points(
                f32::from(bounds.origin.x) + 1.0,
                f32::from(bounds.origin.y) + 1.0,
                w,
                h,
                11.0,
                5,
            );
            let total = pts.len().max(1);
            let sat = if is_dark { 0.58 } else { 0.55 };
            let light = if is_dark { 0.68 } else { 0.52 };
            for i in 0..total {
                let (x0, y0) = pts[i];
                let (x1, y1) = pts[(i + 1) % total];
                let hue = (i as f32 / total as f32 + phase).rem_euclid(1.0);
                let color = gpui::hsla(hue, sat, light, 0.72);
                let mut path = gpui::PathBuilder::stroke(px(2.0));
                path.move_to(gpui::point(px(x0), px(y0)));
                path.line_to(gpui::point(px(x1), px(y1)));
                if let Ok(built) = path.build() {
                    window.paint_path(built, color);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub(crate) fn clamp_split_ratio(ratio: f32) -> f32 {
    ratio.clamp(0.15, 0.85)
}

impl WorkspaceView {
    pub(crate) fn launch_in_dir(&mut self, cwd: std::path::PathBuf, shell_id: Option<&str>) {
        let argv = self.resolve_shell_argv(shell_id);
        let expected_layout_rev = self.data.workspace.layout_rev;
        self.send.send(Command::Action(Action::New {
            argv,
            cwd,
            background: false,
            expected_layout_rev,
        }));
    }

    pub(crate) fn launch_here(&mut self, split: Option<(String, Axis)>, shell_id: Option<&str>) {
        let cwd =
            self.resolve_start_dir_for(split.as_ref().map(|(t, _)| t.as_str()), split.is_some());
        let argv = self.resolve_shell_argv(shell_id);
        let expected_layout_rev = self.data.workspace.layout_rev;
        let action = match split {
            None => Action::New {
                argv,
                cwd,
                background: false,
                expected_layout_rev,
            },
            Some((target, axis)) => {
                let known_panes = self
                    .data
                    .workspace
                    .tabs
                    .iter()
                    .find(|t| t.id == self.tab)
                    .map(|t| panes(t).into_iter().map(|p| p.id.clone()).collect())
                    .unwrap_or_default();
                self.shell.pending_split = Some(PendingSplit {
                    tab_id: self.tab.clone(),
                    parent_pane_id: target.clone(),
                    known_panes,
                });
                Action::PaneSplit {
                    target,
                    axis,
                    argv,
                    cwd,
                    expected_layout_rev,
                }
            }
        };
        self.send.send(Command::Action(action));
    }

    pub(super) fn work_area(
        &mut self,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let area = div().h_full().min_w_0().flex_1().flex().overflow_hidden();
        let tab_opt = self
            .data
            .workspace
            .tabs
            .iter()
            .find(|t| t.id == self.tab)
            .cloned();
        if let Some(tab) = tab_opt {
            let list = panes(&tab);
            let animate =
                !self.prefs.reduced_motion && !cx.reduce_motion() && window.is_window_active();
            let zoom_state = self.shell.zoom.clone().map(|z| {
                let p = self
                    .shell
                    .zoom_anim
                    .as_ref()
                    .filter(|za| za.pane == z)
                    .map_or(1.0, |za| za.sample(animate).0);
                (z, p)
            });
            let is_multi = list.len() > 1;
            if let Some((id, p)) = &zoom_state
                && *p >= 0.999
                && let Some(leaf_p) = list.iter().find(|x| x.id == *id)
            {
                return area.child(self.leaf(leaf_p, false, true, window, cx));
            }
            // Start expand animation only once the new pane actually arrives from the Daemon.
            if let Some(pending) = self.shell.pending_split.clone()
                && pending.tab_id == self.tab
                && let Some((key, from_ratio)) = resolve_pending_split(&tab, &pending)
            {
                self.shell.pending_split = None;
                if animate {
                    self.shell.record_new_split(key, from_ratio, 0.5);
                    window.request_animation_frame();
                }
            }
            return area.child(self.split_tree(
                &tab.layout,
                vertical,
                is_multi,
                zoom_state.as_ref().map(|(id, p)| (id.as_str(), *p)),
                window,
                cx,
            ));
        }
        let glass = self.glass();
        let mut empty = area
            .rounded(px(12.))
            .border_1()
            .border_color(glass.border_subtle(self.theme))
            .bg(glass.bg_terminal(self.theme))
            .items_center()
            .justify_center()
            .flex_col()
            .gap_3();
        if self.data.status["state"] == "ready" {
            empty = empty.child(self.sheet_button(
                "first-terminal",
                self.tr(crate::i18n::Key::NewTerminalLabel),
                cx,
                |v, _| v.launch_here(None, None),
            ));
        }
        empty
    }

    #[allow(clippy::too_many_arguments)]
    fn split_tree(
        &mut self,
        tree: &SplitLayout,
        vertical: bool,
        is_multi: bool,
        zoom_interp: Option<(&str, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tree {
            SplitLayout::Leaf(p) => {
                let is_zoomed = zoom_interp.is_some_and(|(zid, _)| zid == p.id);
                self.leaf(p, is_multi, is_zoomed, window, cx)
            }
            SplitLayout::Split {
                axis,
                first,
                second,
            } => {
                let stacked = vertical || *axis == Axis::Vertical;
                let ratio_key = split_node_key(&self.tab, *axis, first, second);
                let animate =
                    !self.prefs.reduced_motion && !cx.reduce_motion() && window.is_window_active();
                let mut base_ratio = clamp_split_ratio(
                    self.shell
                        .split_ratios
                        .get(&ratio_key)
                        .copied()
                        .unwrap_or(0.5),
                );
                if let Some(anim) = self.shell.split_anims.get(&ratio_key) {
                    let (v, running) = anim.sample(animate);
                    base_ratio = v.clamp(0.05, 0.95);
                    if running {
                        window.request_animation_frame();
                    } else {
                        self.shell.split_anims.remove(&ratio_key);
                    }
                }
                let ratio = if let Some((zid, zp)) = zoom_interp {
                    let in_first = tree_contains(first, zid);
                    let in_second = tree_contains(second, zid);
                    if in_first || in_second {
                        interpolate_zoom_ratio(base_ratio, in_first, zp)
                    } else {
                        base_ratio
                    }
                } else {
                    base_ratio
                };
                let drag_key = ratio_key.clone();
                let reset_key = ratio_key.clone();
                let span_key = ratio_key.clone();
                let div_id = format!(
                    "split-div-{}-{}-{}",
                    u8::from(ratio_key.1),
                    ratio_key.2,
                    ratio_key.3
                );
                let drag_axis = if stacked {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                };
                let t = self.theme;
                let measured_span = self.shell.split_spans.get(&ratio_key).copied();
                let span_est = measured_span.unwrap_or_else(|| {
                    if stacked {
                        f32::from(window.viewport_size().height) * 0.85
                    } else {
                        f32::from(window.viewport_size().width) * 0.72
                    }
                });
                let span_entity = cx.entity();
                let span_measure = gpui::canvas(
                    move |bounds, _, cx| {
                        let span = if stacked {
                            f32::from(bounds.size.height)
                        } else {
                            f32::from(bounds.size.width)
                        };
                        if span > 1.0 && measured_span.is_none_or(|p| (p - span).abs() > 0.5) {
                            span_entity.update(cx, |v, _| {
                                v.shell.split_spans.insert(span_key.clone(), span);
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0();
                let divider = div()
                    .id(div_id)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .group("split-div-grp")
                    .cursor(if stacked {
                        CursorStyle::ResizeUpDown
                    } else {
                        CursorStyle::ResizeLeftRight
                    })
                    .when(stacked, |d| d.w_full().h(px(7.)))
                    .when(!stacked, |d| d.h_full().w(px(7.)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, window, cx| {
                            if e.click_count == 2 {
                                v.shell.split_ratios.insert(reset_key.clone(), 0.5);
                                cx.notify();
                                return;
                            }
                            window.prevent_default();
                            cx.stop_propagation();
                            let start = if drag_axis == Axis::Vertical {
                                f32::from(e.position.y)
                            } else {
                                f32::from(e.position.x)
                            };
                            let span = v
                                .shell
                                .split_spans
                                .get(&drag_key)
                                .copied()
                                .unwrap_or(span_est);
                            v.shell.split_drag =
                                Some((drag_key.clone(), drag_axis, start, base_ratio, span));
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .rounded_full()
                            .bg(rgb(t.accent_primary))
                            .opacity(0.0)
                            .group_hover("split-div-grp", |s| s.opacity(0.55))
                            .when(stacked, |d| d.h(px(3.)).w(px(36.)))
                            .when(!stacked, |d| d.w(px(3.)).h(px(36.))),
                    );
                div()
                    .relative()
                    .min_w_0()
                    .min_h_0()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .when(stacked, |e| e.flex_col())
                    .child(span_measure)
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_grow(ratio)
                            .flex_shrink(1.0)
                            .flex_basis(px(0.0))
                            .child(self.split_tree(
                                first,
                                vertical,
                                is_multi,
                                zoom_interp,
                                window,
                                cx,
                            )),
                    )
                    .child(divider)
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_grow(1.0 - ratio)
                            .flex_shrink(1.0)
                            .flex_basis(px(0.0))
                            .child(self.split_tree(
                                second,
                                vertical,
                                is_multi,
                                zoom_interp,
                                window,
                                cx,
                            )),
                    )
                    .into_any_element()
            }
        }
    }

    fn leaf(
        &self,
        p: &Pane,
        is_multi: bool,
        is_zoomed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &p.id;
        let target = terminal(p);
        let active = self.pane == *id;
        let colors = self.theme;
        let glass = self.glass();
        let mode = self.prefs.effective_pane_header_mode();
        let show_pill = should_show_floating_pill(mode, is_multi, is_zoomed);
        let select = id.clone();
        let menu_tab_id = self.tab.clone();
        let menu_pane_id = id.clone();
        let menu_target = target.clone();
        let menu_layout_rev = self.data.workspace.layout_rev;
        let menu_meta = &self.data.metadata[target.as_str()];
        let menu_running = menu_meta["running"] == true;
        let menu_title = crate::sidebar::resolve_display_title(
            menu_meta["title"].as_str(),
            menu_meta["cwd"].as_str(),
            target,
        )
        .unwrap_or_default();
        let menu_cwd = menu_meta["cwd"].as_str().unwrap_or("").to_owned();
        let drop_pane_id = id.clone();
        let drop_target = target.clone();
        let mut leaf = div()
            .id(format!("pane-{id}"))
            .relative()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(if active && is_multi {
                crate::theme::with_alpha(colors.accent_primary, 0.42)
            } else {
                glass.border_subtle(colors)
            })
            .bg(glass.bg_terminal(colors))
            .on_drop(
                cx.listener(move |v, drag: &crate::readonly_panel::DragPath, _, cx| {
                    let meta = &v.data.metadata[drop_target.as_str()];
                    let writable_local = v.pane_matches(&drop_pane_id, &drop_target)
                        && meta["remote"] == false
                        && v.data.frames.get(&drop_target).is_some_and(|f| f.control);
                    if !writable_local {
                        v.shell
                            .show_toast(v.tr(crate::i18n::Key::DropTargetUnavailable));
                        cx.notify();
                        return;
                    }
                    if let Some(text) = format_dropped_path(&drag.0) {
                        if let Some(frame) = v.data.frames.get(&drop_target) {
                            v.send.send(Command::Input(
                                drop_target.clone(),
                                crate::TerminalInput::Paste {
                                    revision: frame.grid.revision,
                                    text,
                                },
                            ));
                        }
                    } else {
                        // Never mutate clipboard silently or send unsafe metacharacters to PTY.
                        v.shell.show_toast(v.tr(crate::i18n::Key::DropPathRejected));
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, window, cx| {
                    if !v.blocked() {
                        v.dismiss_popups();
                        window.focus(&v.focus, cx);
                        v.select(v.tab.clone(), select.clone(), cx);
                        if let Some(frame) = v.active_frame()
                            && !frame.control
                        {
                            v.send.send(Command::TakeControl(frame.target.clone()));
                        }
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    if v.blocked() {
                        return;
                    }
                    if v.prefs.right_click_quick_action && !e.modifiers.shift {
                        if !v.find.open && v.pane_matches(&menu_pane_id, &menu_target) {
                            match v.selection_status_for(&menu_target) {
                                crate::terminal_canvas::selection::SelectionStatus::Valid(_) => {
                                    v.copy_selection_for(&menu_target, cx);
                                    v.clear_selection(cx);
                                }
                                crate::terminal_canvas::selection::SelectionStatus::Stale => {
                                    v.clear_selection(cx);
                                }
                                crate::terminal_canvas::selection::SelectionStatus::None => {
                                    if let Some(frame) =
                                        v.data.frames.get(&menu_target).filter(|f| f.control)
                                        && let Some(item) = cx.read_from_clipboard()
                                        && let Some(text) = item.text().filter(|s| !s.is_empty())
                                    {
                                        v.pasting_target = Some((
                                            menu_target.clone(),
                                            std::time::Instant::now() + Duration::from_millis(650),
                                        ));
                                        v.send.send(Command::Input(
                                            menu_target.clone(),
                                            crate::TerminalInput::Paste {
                                                revision: frame.grid.revision,
                                                text,
                                            },
                                        ));
                                    }
                                }
                            }
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    v.dismiss_popups();
                    v.term_menu = Some(TermMenu {
                        tab_id: menu_tab_id.clone(),
                        pane_id: menu_pane_id.clone(),
                        target: menu_target.clone(),
                        layout_rev: menu_layout_rev,
                        running: menu_running,
                        title: menu_title.clone(),
                        cwd: menu_cwd.clone(),
                        x: f32::from(e.position.x),
                        y: f32::from(e.position.y),
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let control_summary = resolve_control_summary(
            target,
            &self.data.metadata[target],
            &self.data.access,
            &self.data.agents,
        );
        let content = div().flex_1().min_h_0().w_full().overflow_hidden();
        if let Some(frame) = self.data.frames.get(target) {
            let search = self
                .find
                .open
                .then(|| self.data.search.get(target))
                .flatten()
                .filter(|r| {
                    self.find.target.as_deref() == Some(target.as_str())
                        && !self.find.query.is_empty()
                        && r.match_offset == Some(frame.grid.offset)
                })
                .cloned();
            let hovering_link = self
                .ime
                .hovered_url
                .as_ref()
                .is_some_and(|(t, ..)| t == target);
            leaf = leaf.child(content.child(terminal_canvas(
                self.tab.clone(),
                id.clone(),
                frame.clone(),
                colors,
                glass,
                active,
                hovering_link,
                self.prefs.font_family.clone(),
                self.prefs.font_size,
                self.prefs.line_height,
                self.effective_cursor_kind(),
                search,
                self.tr(crate::i18n::Key::ScrollToBottom),
                self.send.clone(),
                window,
                cx,
            )));
            if self.ime.show_history_notice(target) {
                leaf = leaf.child(
                    crate::ui_tokens::popover_surface(colors, glass)
                        .absolute()
                        .right(px(14.))
                        .bottom(px(48.))
                        .px_2p5()
                        .py_1()
                        .rounded(px(crate::ui_tokens::RADIUS_CTRL))
                        .text_size(px(crate::ui_tokens::TEXT_SM))
                        .text_color(gpui::rgb(colors.state_blocked))
                        .child(self.tr(crate::i18n::Key::HistoryExpiredFollowingOutput)),
                );
            }
        } else {
            let label = if matches!(
                control_summary.owner,
                ControlOwner::Agent { .. } | ControlOwner::WaitingForAgent
            ) {
                self.tr(crate::i18n::Key::WaitingForAgent)
            } else if self.data.metadata[target]["running"] == true {
                self.tr(crate::i18n::Key::OpeningView)
            } else {
                self.tr(crate::i18n::Key::TerminalEnded)
            };
            leaf = leaf.child(
                content
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(colors.text_secondary))
                    .child(label),
            );
        }
        let animate =
            !self.prefs.reduced_motion && !cx.reduce_motion() && window.is_window_active();
        if matches!(control_summary.owner, ControlOwner::Agent { .. }) {
            leaf = leaf.child(rainbow_agent_border(colors.is_dark, animate, self.started));
        }
        if matches!(
            control_summary.owner,
            ControlOwner::Agent { .. } | ControlOwner::WaitingForAgent
        ) {
            let take_target = target.clone();
            let revoke_id = control_summary.revoke_trust_id.clone();
            let status_text = match &control_summary.owner {
                ControlOwner::Agent { label } => {
                    format!("{label} · {}", self.tr(crate::i18n::Key::AgentHeld))
                }
                ControlOwner::WaitingForAgent => {
                    self.tr(crate::i18n::Key::WaitingForAgent).to_owned()
                }
                ControlOwner::LocalOnly | ControlOwner::UserLocked => unreachable!(),
            };
            let take_label = self.tr(crate::i18n::Key::TakeOver);
            let revoke_label = self.tr(crate::i18n::Key::RevokeAgent);
            let revoke_tip = self.tr(crate::i18n::Key::RevokeAgentTip);
            let pill = crate::ui_tokens::popover_surface(colors, glass)
                .id(format!("pane-ctrl-pill-{id}"))
                .occlude()
                .rounded_full()
                .border_1()
                .border_color(glass.border_strong(colors))
                .shadow_md()
                .px_3()
                .py(px(5.))
                .flex()
                .items_center()
                .gap_2()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Icon::new(IconName::Bot)
                        .size(IconSize::Xs)
                        .color(rgb(colors.accent_primary)),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(colors.text_secondary))
                        .child(status_text),
                )
                .child(
                    div()
                        .id(format!("pane-takeover-{id}"))
                        .cursor_pointer()
                        .px_2p5()
                        .py(px(2.))
                        .rounded_full()
                        .border_1()
                        .border_color(glass.border_strong(colors))
                        .bg(glass.card_bg(colors))
                        .text_size(px(11.5))
                        .text_color(rgb(colors.text_primary))
                        .hover(move |s| s.bg(glass.hover_overlay(colors)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.send.send(Command::TakeControl(take_target.clone()));
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(take_label),
                )
                .when_some(revoke_id, |row, trust_id| {
                    row.child(
                        div()
                            .id(format!("pane-revoke-{id}"))
                            .cursor_pointer()
                            .px_2p5()
                            .py(px(2.))
                            .rounded_full()
                            .border_1()
                            .border_color(crate::theme::with_alpha(colors.state_error, 0.38))
                            .bg(crate::theme::with_alpha(colors.state_error, 0.14))
                            .text_size(px(11.5))
                            .text_color(rgb(colors.state_error))
                            .tooltip(Tooltip::text(revoke_tip))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.send.send(Command::Action(Action::AccessRevoke {
                                    target: trust_id.clone(),
                                }));
                                cx.stop_propagation();
                                cx.notify();
                            }))
                            .child(revoke_label),
                    )
                });
            leaf = leaf.child(
                div()
                    .absolute()
                    .bottom(px(12.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(pill),
            );
        }
        let find_p = if active {
            self.shell.find_morph.sample(animate).0
        } else {
            0.0
        };
        let pill_fade = if active { 1.0 - find_p } else { 1.0 };
        if show_pill && pill_fade > 0.01 {
            leaf = leaf.child(self.floating_pane_pill(p, is_multi, is_zoomed, pill_fade, cx));
        }
        if active && find_p > 0.01 {
            leaf = leaf.child(self.find_bar_overlay(find_p, window, cx));
        }
        if active
            && !self.prefs.reduced_motion
            && window.is_window_active()
            && window.is_visible()
            && is_multi
            && let Some(start) = self.shell.flash
        {
            let duration = Duration::from_millis(MotionTokens::STANDARD.normal_ms.into());
            let phase = start.elapsed().as_secs_f32() / duration.as_secs_f32();
            if phase < 1. {
                window.request_animation_frame();
                leaf = leaf.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(11.))
                        .border_2()
                        .border_color(rgb(colors.accent_primary))
                        .opacity(0.65 * (1. - phase).powi(2)),
                );
            }
        }
        leaf.into_any_element()
    }

    fn floating_pane_pill(
        &self,
        p: &Pane,
        is_multi: bool,
        is_zoomed: bool,
        visibility: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = &p.id;
        let t = self.theme;
        let glass = self.glass();
        let split_r_id = id.clone();
        let split_d_id = id.clone();
        let zoom_tab = self.tab.clone();
        let zoom_id = id.clone();
        let zoom_target = terminal(p).clone();
        let close_id = id.clone();
        let find_tab = self.tab.clone();
        let find_pane = id.clone();
        let target = terminal(p);
        let find_target = target.clone();
        let meta = &self.data.metadata[target.as_str()];
        let close_title = crate::sidebar::resolve_display_title(
            meta["title"].as_str(),
            meta["cwd"].as_str(),
            target,
        )
        .unwrap_or_default();
        let close_cwd = meta["cwd"].as_str().unwrap_or("").to_owned();
        let layout_rev = self.data.workspace.layout_rev;
        let running = meta["running"] == true;
        let always_visible = matches!(
            self.prefs.effective_pane_header_mode(),
            PaneHeaderMode::Always | PaneHeaderMode::FloatingPill
        ) || is_zoomed;
        let pill_btn = |btn_id: String, icon: IconName, tip: &'static str| {
            div()
                .id(btn_id)
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .tooltip(ely_gpui_component::primitives::Tooltip::text(tip))
                .hover(move |s| s.bg(glass.hover_overlay(t)))
                .child(
                    Icon::new(icon)
                        .size(ely_gpui_component::theme::IconSize::Xs)
                        .color(rgb(t.text_secondary)),
                )
        };
        // High-legibility surface over dense terminal output while keeping the compact hover zone.
        let pill_bg = glass.bg_popover(t);
        let zone_id = format!("fp-zone-{id}");
        let zone_grp = format!("pane-pill-zone-{id}");
        div()
            .id(zone_id)
            .group(zone_grp.clone())
            .absolute()
            .top_0()
            .right_0()
            .h(px(44.))
            .flex()
            .items_start()
            .justify_end()
            .pt(px(8. - 4. * (1. - visibility)))
            .pr(px(10.))
            .pl(px(22.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .p(px(2.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(glass.border_strong(t))
                    .bg(pill_bg)
                    .shadow_md()
                    .opacity(if always_visible {
                        0.94 * visibility
                    } else {
                        0.0
                    })
                    .group_hover(zone_grp, move |s| s.opacity(visibility))
                    .child(
                        pill_btn(
                            format!("fp-split-r-{id}"),
                            IconName::Columns2,
                            self.tr(crate::i18n::Key::SplitRight),
                        )
                        .on_click(cx.listener(move |v, _, _, _| {
                            v.launch_here(Some((split_r_id.clone(), Axis::Horizontal)), None);
                        })),
                    )
                    .child(
                        pill_btn(
                            format!("fp-split-d-{id}"),
                            IconName::Rows2,
                            self.tr(crate::i18n::Key::SplitBelow),
                        )
                        .on_click(cx.listener(move |v, _, _, _| {
                            v.launch_here(Some((split_d_id.clone(), Axis::Vertical)), None);
                        })),
                    )
                    .when(is_multi || is_zoomed, |d| {
                        d.child(
                            pill_btn(
                                format!("fp-zoom-{id}"),
                                if is_zoomed {
                                    IconName::Minimize2
                                } else {
                                    IconName::Maximize2
                                },
                                self.tr(if is_zoomed {
                                    crate::i18n::Key::RestorePane
                                } else {
                                    crate::i18n::Key::ZoomPane
                                }),
                            )
                            .on_click(cx.listener(
                                move |v, _, window, cx| {
                                    if v.pane_matches(&zoom_id, &zoom_target) {
                                        let animated = !v.prefs.reduced_motion
                                            && !cx.reduce_motion()
                                            && window.is_window_active();
                                        if is_zoomed {
                                            v.shell.start_zoom(None, animated);
                                        } else {
                                            v.select(zoom_tab.clone(), zoom_id.clone(), cx);
                                            v.shell.start_zoom(Some(zoom_id.clone()), animated);
                                        }
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                    })
                    .child(
                        pill_btn(
                            format!("fp-find-{id}"),
                            IconName::Search,
                            self.tr(crate::i18n::Key::Find),
                        )
                        .on_click(cx.listener(move |v, _, window, cx| {
                            if v.pane_matches(&find_pane, &find_target) {
                                v.select(find_tab.clone(), find_pane.clone(), cx);
                                v.open_find_bar(window, cx);
                            }
                        })),
                    )
                    .when(is_multi && !is_zoomed, |d| {
                        d.child(
                            pill_btn(
                                format!("fp-close-{id}"),
                                IconName::X,
                                self.tr(crate::i18n::Key::ClosePane),
                            )
                            .on_click(cx.listener(
                                move |v, _, _, cx| {
                                    if running {
                                        v.shell.confirm_pane_named(
                                            close_id.clone(),
                                            layout_rev,
                                            close_title.clone(),
                                            close_cwd.clone(),
                                        );
                                        cx.notify();
                                    } else {
                                        v.send.send(Command::Action(Action::PaneClose {
                                            target: close_id.clone(),
                                            terminate: false,
                                            expected_layout_rev: layout_rev,
                                        }));
                                    }
                                },
                            )),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// Escapes a dragged filesystem path so pasting/dropping it into a shell
/// yields a single literal token (adds trailing space for rapid chaining).
/// Returns `None` if the path contains control characters or shell expansion
/// metacharacters (`$`, `` ` ``, `"`, `%`, `!`) that cannot be safely quoted
/// without knowing the receiving program/shell.
pub(crate) fn format_dropped_path(path: &std::path::Path) -> Option<String> {
    let raw = path.display().to_string();
    if raw
        .chars()
        .any(|c| c.is_control() || matches!(c, '\r' | '\n' | '\0' | '$' | '`' | '"' | '%' | '!'))
    {
        return None;
    }
    let needs_quote = raw
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '&' | ';' | '\''));
    Some(if needs_quote {
        format!("\"{raw}\" ")
    } else {
        format!("{raw} ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: &str) -> SplitLayout {
        SplitLayout::Leaf(Pane {
            id: id.into(),
            content: loom_core::ContentRef::Terminal(loom_core::TerminalRef {
                terminal_id: format!("t_{id}"),
            }),
        })
    }

    fn tab_with(id: &str, layout: SplitLayout) -> loom_core::Tab {
        loom_core::Tab {
            id: id.into(),
            group_id: None,
            layout,
        }
    }

    #[test]
    fn pending_split_waits_for_new_pane_and_targets_only_new_node() {
        let ab = tab_with(
            "tab1",
            SplitLayout::Split {
                axis: Axis::Horizontal,
                first: Box::new(leaf("A")),
                second: Box::new(leaf("B")),
            },
        );
        let pending = PendingSplit {
            tab_id: "tab1".into(),
            parent_pane_id: "B".into(),
            known_panes: BTreeSet::from(["A".into(), "B".into()]),
        };
        // Before Daemon adds C, existing A|B must NOT trigger a replay animation.
        assert!(resolve_pending_split(&ab, &pending).is_none());

        let abc = tab_with(
            "tab1",
            SplitLayout::Split {
                axis: Axis::Horizontal,
                first: Box::new(leaf("A")),
                second: Box::new(SplitLayout::Split {
                    axis: Axis::Vertical,
                    first: Box::new(leaf("B")),
                    second: Box::new(leaf("C")),
                }),
            },
        );
        let (key, from_ratio) = resolve_pending_split(&abc, &pending).expect("should match B/C");
        assert_eq!(key, ("tab1".into(), true, "B".into(), "C".into()));
        assert_eq!(from_ratio, 1.0);
    }

    #[test]
    fn split_node_key_survives_sibling_split_and_close() {
        let ab = tab_with(
            "tab1",
            SplitLayout::Split {
                axis: Axis::Horizontal,
                first: Box::new(leaf("A")),
                second: Box::new(leaf("B")),
            },
        );
        let ac_b = tab_with(
            "tab1",
            SplitLayout::Split {
                axis: Axis::Horizontal,
                first: Box::new(SplitLayout::Split {
                    axis: Axis::Vertical,
                    first: Box::new(leaf("A")),
                    second: Box::new(leaf("C")),
                }),
                second: Box::new(leaf("B")),
            },
        );
        let keys_ab = collect_split_keys(&[ab]);
        let keys_acb = collect_split_keys(&[ac_b]);
        assert!(keys_ab.contains(&("tab1".into(), false, "A".into(), "B".into())));
        assert!(keys_acb.contains(&("tab1".into(), false, "A".into(), "B".into())));
        assert!(keys_acb.contains(&("tab1".into(), true, "A".into(), "C".into())));

        let bc_after_close_a = tab_with(
            "tab1",
            SplitLayout::Split {
                axis: Axis::Vertical,
                first: Box::new(leaf("B")),
                second: Box::new(leaf("C")),
            },
        );
        let keys_bc = collect_split_keys(&[bc_after_close_a]);
        assert_eq!(
            keys_bc,
            BTreeSet::from([("tab1".into(), true, "B".into(), "C".into())])
        );
    }

    #[test]
    fn dropped_path_quotes_spaces_and_rejects_unsafe_chars() {
        assert_eq!(
            format_dropped_path(std::path::Path::new("src/main.rs")).as_deref(),
            Some("src/main.rs ")
        );
        assert_eq!(
            format_dropped_path(std::path::Path::new("C:\\My Folder\\a.txt")).as_deref(),
            Some("\"C:\\My Folder\\a.txt\" ")
        );
        assert_eq!(
            format_dropped_path(std::path::Path::new("C:\\中文目录\\测试.txt")).as_deref(),
            Some("C:\\中文目录\\测试.txt ")
        );
        for bad in [
            "bad\npath.txt",
            "bad\rpath.txt",
            "bad\0path.txt",
            "C:\\test\\$HOME.txt",
            "/tmp/a\"b",
            "/tmp/`id`",
            "C:\\%PATH%\\a",
            "/tmp/foo!bar",
        ] {
            assert!(
                format_dropped_path(std::path::Path::new(bad)).is_none(),
                "expected reject for {bad:?}"
            );
        }
    }

    #[test]
    fn split_ratio_clamps_safely() {
        assert_eq!(clamp_split_ratio(0.0), 0.15);
        assert_eq!(clamp_split_ratio(1.0), 0.85);
        assert!((clamp_split_ratio(0.5) - 0.5).abs() < 0.001);
    }

    #[test]
    fn resolve_control_summary_distinguishes_four_states_and_exact_agent_trust() {
        let empty_access = serde_json::json!({"trusts": [], "approvals": []});
        let access = serde_json::json!({
            "trusts": [
                {"id": "tr_1", "origin_terminal_id": "t_codex_1"},
                {"id": "tr_2", "origin_terminal_id": "t_other"}
            ],
            "approvals": []
        });
        let desktop_meta = serde_json::json!({"control": {"holder": "owner", "human_override_locked": true, "handed_back": false}});
        // Pure local terminal with no trust/approval/agent stays LocalOnly.
        assert_eq!(
            resolve_control_summary("t1", &desktop_meta, &empty_access, &[]),
            ControlSummary {
                owner: ControlOwner::LocalOnly,
                revoke_trust_id: None
            }
        );
        // Trust present promotes desktop-held terminal to UserLocked.
        assert_eq!(
            resolve_control_summary("t1", &desktop_meta, &access, &[]),
            ControlSummary {
                owner: ControlOwner::UserLocked,
                revoke_trust_id: None
            }
        );

        let hb_meta = serde_json::json!({"control": {"holder": null, "human_override_locked": false, "handed_back": true}});
        assert_eq!(
            resolve_control_summary("t1", &hb_meta, &access, &[]),
            ControlSummary {
                owner: ControlOwner::WaitingForAgent,
                revoke_trust_id: None
            }
        );

        let agent_meta = serde_json::json!({"control": {"holder": "t_codex_1", "human_override_locked": false, "handed_back": true}});
        assert_eq!(
            resolve_control_summary("t1", &agent_meta, &access, &[]),
            ControlSummary {
                owner: ControlOwner::Agent {
                    label: "Codex".into()
                },
                revoke_trust_id: Some("tr_1".into())
            }
        );
    }

    #[test]
    fn rounded_rect_perimeter_stays_within_bounds_and_rounds_corners() {
        let pts = rounded_rect_perimeter_points(1.0, 1.0, 100.0, 60.0, 11.0, 4);
        assert!(pts.len() >= 32);
        for &(x, y) in &pts {
            assert!((1.0..=101.0).contains(&x));
            assert!((1.0..=61.0).contains(&y));
        }
        // Top-left corner square (1,1) must be excluded by the 11px corner arc.
        assert!(pts.iter().all(|&(x, y)| (x - 1.0) + (y - 1.0) >= 2.0));
    }

    #[test]
    fn pane_header_modes_and_zoom_interpolation_match_spec() {
        assert!(!should_show_floating_pill(
            PaneHeaderMode::Auto,
            false,
            false
        ));
        assert!(should_show_floating_pill(PaneHeaderMode::Auto, true, false));
        assert!(should_show_floating_pill(PaneHeaderMode::Auto, false, true));
        assert!(should_show_floating_pill(
            PaneHeaderMode::Always,
            false,
            false
        ));
        assert!(should_show_floating_pill(
            PaneHeaderMode::FloatingPill,
            true,
            false
        ));
        assert!(!should_show_floating_pill(PaneHeaderMode::Off, true, false));
        assert!(should_show_floating_pill(PaneHeaderMode::Off, false, true));
        assert!((interpolate_zoom_ratio(0.5, true, 0.0) - 0.5).abs() < 1e-4);
        assert!((interpolate_zoom_ratio(0.5, true, 1.0) - 0.99).abs() < 1e-4);
        assert!((interpolate_zoom_ratio(0.5, false, 1.0) - 0.01).abs() < 1e-4);
        assert!((interpolate_zoom_ratio(0.4, true, 0.5) - 0.7).abs() < 1e-4);
    }
}
