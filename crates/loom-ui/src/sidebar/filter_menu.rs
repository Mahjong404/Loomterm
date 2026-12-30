//! Anchored cascade filter menu for the sidebar (Group By / Sort By / Filters)
//! with current-selection summaries, viewport-aware flip, and safe-triangle corridor.
use crate::{
    WorkspaceView,
    i18n::Key,
    ui_tokens::{POPOVER_MS, RADIUS_BADGE, TEXT_SM, clamp_popup_pos, popover_surface, spring_soft},
    workspace::{SidebarGroupMode, SidebarSortMode},
};
use ely_gpui_component::{
    primitives::{Icon, IconName},
    theme::IconSize,
};
use gpui::{
    AnyElement, Bounds, Context, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement,
    Pixels, Point, StatefulInteractiveElement, Styled, Window, canvas, div, prelude::FluentBuilder,
    px, rgb,
};
use loom_core::AgentFilter;
use std::time::Instant;

const PARENT_W: f32 = 224.0;
const PARENT_H_EST: f32 = 112.0;
const SUB_W: f32 = 176.0;
const ROW_H: f32 = 30.0;
const PAD: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterSubmenu {
    Group,
    Sort,
    Status,
}

impl FilterSubmenu {
    fn index(self) -> usize {
        match self {
            Self::Group => 0,
            Self::Sort => 1,
            Self::Status => 2,
        }
    }

    fn est_height(self) -> f32 {
        let count: usize = match self {
            Self::Group => 2,
            Self::Sort => 3,
            Self::Status => 5,
        };
        PAD * 2.0 + count as f32 * ROW_H + count.saturating_sub(1) as f32 * 2.0
    }
}

#[derive(Default, Debug)]
pub(crate) struct FilterMenuState {
    pub open: bool,
    pub active: Option<FilterSubmenu>,
    pub opened_at: Option<Instant>,
    pub parent_bounds: Option<Bounds<Pixels>>,
    pub submenu_bounds: Option<Bounds<Pixels>>,
    pub anchor_pointer: Option<Point<Pixels>>,
}

impl FilterMenuState {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.active = None;
        self.opened_at = None;
        self.submenu_bounds = None;
        self.anchor_pointer = None;
    }

    pub(crate) fn open_now(&mut self) {
        self.open = true;
        self.active = None;
        self.opened_at = Some(Instant::now());
        self.submenu_bounds = None;
        self.anchor_pointer = None;
    }
}

/// Returns `(left, top, opens_right)` for the cascade submenu, flipping left near the viewport edge.
pub(super) fn submenu_origin(
    parent_x: f32,
    parent_w: f32,
    row_y: f32,
    sub_w: f32,
    sub_h: f32,
    vp_w: f32,
    vp_h: f32,
) -> (f32, f32, bool) {
    let opens_right = parent_x + parent_w + sub_w + 8.0 <= vp_w;
    let raw_x = if opens_right {
        parent_x + parent_w - 2.0
    } else {
        parent_x - sub_w + 2.0
    };
    let max_x = (vp_w - sub_w - 8.0).max(8.0);
    let max_y = (vp_h - sub_h - 8.0).max(8.0);
    (
        raw_x.clamp(8.0, max_x),
        (row_y - 4.0).clamp(8.0, max_y),
        opens_right,
    )
}

fn cross(o: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

pub(super) fn point_in_triangle(
    p: (f32, f32),
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
) -> bool {
    let d1 = cross(p, a, b);
    let d2 = cross(p, b, c);
    let d3 = cross(p, c, a);
    let has_neg = d1 < -0.5 || d2 < -0.5 || d3 < -0.5;
    let has_pos = d1 > 0.5 || d2 > 0.5 || d3 > 0.5;
    !(has_neg && has_pos)
}

/// Checks whether moving from `anchor` to `pointer` travels diagonally toward the open
/// submenu (safe triangle) or crosses the narrow gap bridge between parent and submenu.
pub(super) fn in_safe_corridor(
    pointer: (f32, f32),
    anchor: (f32, f32),
    sub: (f32, f32, f32, f32),
    opens_right: bool,
) -> bool {
    let (sub_l, sub_t, sub_w, sub_h) = sub;
    let near_x = if opens_right { sub_l } else { sub_l + sub_w };
    let pad_y = 8.0;
    let top = sub_t - pad_y;
    let bot = sub_t + sub_h + pad_y;

    // Narrow bridge strip directly next to the submenu edge prevents gap drop-out.
    let in_bridge = pointer.1 >= top
        && pointer.1 <= bot
        && if opens_right {
            pointer.0 >= near_x - 8.0 && pointer.0 <= near_x + 4.0
        } else {
            pointer.0 <= near_x + 8.0 && pointer.0 >= near_x - 4.0
        };
    if in_bridge {
        return true;
    }

    let moving_toward = if opens_right {
        pointer.0 >= anchor.0 + 1.0
    } else {
        pointer.0 <= anchor.0 - 1.0
    };
    moving_toward && point_in_triangle(pointer, anchor, (near_x, top), (near_x, bot))
}

fn bounds_changed(prev: Option<Bounds<Pixels>>, next: Bounds<Pixels>) -> bool {
    let Some(p) = prev else {
        return true;
    };
    (f32::from(p.origin.x) - f32::from(next.origin.x)).abs() > 0.5
        || (f32::from(p.origin.y) - f32::from(next.origin.y)).abs() > 0.5
        || (f32::from(p.size.width) - f32::from(next.size.width)).abs() > 0.5
        || (f32::from(p.size.height) - f32::from(next.size.height)).abs() > 0.5
}

impl WorkspaceView {
    pub(crate) fn filter_dropdown(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let fs = (self.prefs.ui_font_size - 1.0).max(11.0);
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let max_h = (vp_h - 16.0).max(120.0);

        let (raw_x, raw_y) = match self.shell.filter_btn_bounds {
            Some(b) => (f32::from(b.origin.x), f32::from(b.bottom()) + 4.0),
            None => (56.0, 88.0),
        };
        let (left_x, top_y) = clamp_popup_pos(raw_x, raw_y, PARENT_W, PARENT_H_EST, vp_w, vp_h);

        let (enter_opacity, enter_top) =
            if self.prefs.reduced_motion || cx.reduce_motion() || !window.is_window_active() {
                (1.0, top_y)
            } else if let Some(started) = self.filter_menu.opened_at {
                let p =
                    (started.elapsed().as_secs_f32() * 1000.0 / POPOVER_MS as f32).clamp(0.0, 1.0);
                if p < 1.0 {
                    window.request_animation_frame();
                }
                let s = spring_soft(p);
                (p, top_y - 6.0 * (1.0 - s))
            } else {
                (1.0, top_y)
            };

        let parent_entity = cx.entity();
        let prev_parent = self.filter_menu.parent_bounds;
        let parent_measure = canvas(
            move |bounds, _, cx| {
                if bounds_changed(prev_parent, bounds) {
                    parent_entity.update(cx, |v, _| {
                        v.filter_menu.parent_bounds = Some(bounds);
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        let grp_summary = match self.group_mode {
            SidebarGroupMode::Repo => self.tr(Key::GroupByRepo),
            SidebarGroupMode::Flat => self.tr(Key::FlatList),
        };
        let sort_summary = match self.sort_mode {
            SidebarSortMode::Recent => self.tr(Key::SortRecent),
            SidebarSortMode::Name => self.tr(Key::SortName),
            SidebarSortMode::Priority => self.tr(Key::SortPriority),
        };
        let status_summary = match self.filter {
            AgentFilter::All => self.tr(Key::All),
            AgentFilter::Attention => self.tr(Key::Attention),
            AgentFilter::Waiting => self.tr(Key::BlockedLabel),
            AgentFilter::Failed => self.tr(Key::Error),
            AgentFilter::UnreadDone => self.tr(Key::UnreadDone),
        };

        let active_sub = self.filter_menu.active;
        let parent_rect = self
            .filter_menu
            .parent_bounds
            .map_or((left_x, top_y, PARENT_W), |b| {
                (
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width).max(PARENT_W),
                )
            });
        let sub_rect_info = active_sub.map(|sub| {
            let row_y = parent_rect.1 + PAD + sub.index() as f32 * (ROW_H + 2.0);
            let est_h = sub.est_height().min(max_h);
            let (sx, sy, opens_right) = submenu_origin(
                parent_rect.0,
                parent_rect.2,
                row_y,
                SUB_W,
                est_h,
                vp_w,
                vp_h,
            );
            let measured = self
                .filter_menu
                .submenu_bounds
                .map_or((sx, sy, SUB_W, est_h), |b| {
                    (
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width).max(SUB_W),
                        f32::from(b.size.height).max(ROW_H),
                    )
                });
            (sub, sx, sy, opens_right, measured)
        });

        let mut parent = popover_surface(t, glass)
            .id("filter-dropdown")
            .absolute()
            .left(px(left_x))
            .top(px(enter_top))
            .w(px(PARENT_W))
            .p(px(PAD))
            .opacity(enter_opacity)
            .flex()
            .flex_col()
            .gap(px(2.))
            .occlude()
            .child(parent_measure);

        for (sub, label, summary) in [
            (FilterSubmenu::Group, self.tr(Key::GroupBy), grp_summary),
            (FilterSubmenu::Sort, self.tr(Key::SortBy), sort_summary),
            (FilterSubmenu::Status, self.tr(Key::Filters), status_summary),
        ] {
            let is_open = active_sub == Some(sub);
            let check_corridor =
                sub_rect_info.map(|(_, _, _, opens_right, rect)| (opens_right, rect));
            parent = parent.child(
                div()
                    .id(format!("flt-cat-{sub:?}"))
                    .h(px(ROW_H))
                    .px_2p5()
                    .rounded(px(RADIUS_BADGE))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(px(fs))
                    .when(is_open, |d| d.bg(glass.selected_fill(t)))
                    .hover(move |d| d.bg(glass.hover_overlay(t)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(if is_open {
                                t.accent_primary
                            } else {
                                t.text_primary
                            }))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(t.text_secondary))
                                    .child(summary),
                            )
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(IconSize::Xs)
                                    .color(rgb(t.text_secondary)),
                            ),
                    )
                    .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                        let ptr = (f32::from(e.position.x), f32::from(e.position.y));
                        if v.filter_menu.active == Some(sub) {
                            v.filter_menu.anchor_pointer = Some(e.position);
                            return;
                        }
                        if let (Some(anchor), Some((opens_right, rect))) =
                            (v.filter_menu.anchor_pointer, check_corridor)
                            && in_safe_corridor(
                                ptr,
                                (f32::from(anchor.x), f32::from(anchor.y)),
                                rect,
                                opens_right,
                            )
                        {
                            return;
                        }
                        v.filter_menu.active = Some(sub);
                        v.filter_menu.submenu_bounds = None;
                        v.filter_menu.anchor_pointer = Some(e.position);
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.filter_menu.active == Some(sub) {
                            v.filter_menu.active = None;
                            v.filter_menu.submenu_bounds = None;
                            v.filter_menu.anchor_pointer = None;
                        } else {
                            v.filter_menu.active = Some(sub);
                            v.filter_menu.submenu_bounds = None;
                            v.filter_menu.anchor_pointer = None;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }

        let mut layer = div()
            .id("filter-cascade-layer")
            .absolute()
            .inset_0()
            .child(parent);

        if let Some((sub, sx, sy, _, _)) = sub_rect_info {
            let sub_entity = cx.entity();
            let prev_sub = self.filter_menu.submenu_bounds;
            let sub_measure = canvas(
                move |bounds, _, cx| {
                    if bounds_changed(prev_sub, bounds) {
                        sub_entity.update(cx, |v, _| {
                            v.filter_menu.submenu_bounds = Some(bounds);
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0();

            let opt_row = |id: String, label: &'static str, active: bool| {
                div()
                    .id(id)
                    .h(px(ROW_H))
                    .px_2p5()
                    .rounded(px(RADIUS_BADGE))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(fs))
                    .when(active, |d| {
                        d.bg(glass.selected_fill(t))
                            .text_color(rgb(t.accent_primary))
                    })
                    .when(!active, |d| d.text_color(rgb(t.text_primary)))
                    .hover(move |d| d.bg(glass.hover_overlay(t)))
                    .child(div().truncate().child(label))
                    .when(active, |d| {
                        d.child(
                            Icon::new(IconName::Check)
                                .size(IconSize::Xs)
                                .color(rgb(t.accent_primary)),
                        )
                    })
            };

            let mut submenu = popover_surface(t, glass)
                .id("filter-submenu")
                .absolute()
                .left(px(sx))
                .top(px(sy))
                .w(px(SUB_W))
                .max_h(px(max_h))
                .overflow_y_scroll()
                .p(px(PAD))
                .flex()
                .flex_col()
                .gap(px(2.))
                .occlude()
                .on_mouse_move(cx.listener(|v, _, _, _| {
                    // Once inside the submenu, clear the apex so returning to parent rows responds immediately.
                    v.filter_menu.anchor_pointer = None;
                }))
                .child(sub_measure);

            match sub {
                FilterSubmenu::Group => {
                    for (mode, label) in [
                        (SidebarGroupMode::Repo, self.tr(Key::GroupByRepo)),
                        (SidebarGroupMode::Flat, self.tr(Key::FlatList)),
                    ] {
                        let active = self.group_mode == mode;
                        submenu = submenu.child(
                            opt_row(format!("grp-opt-{mode:?}"), label, active).on_click(
                                cx.listener(move |v, _, _, cx| {
                                    v.group_mode = mode;
                                    v.dismiss_popups();
                                    cx.notify();
                                }),
                            ),
                        );
                    }
                }
                FilterSubmenu::Sort => {
                    for (mode, label) in [
                        (SidebarSortMode::Recent, self.tr(Key::SortRecent)),
                        (SidebarSortMode::Name, self.tr(Key::SortName)),
                        (SidebarSortMode::Priority, self.tr(Key::SortPriority)),
                    ] {
                        let active = self.sort_mode == mode;
                        submenu = submenu.child(
                            opt_row(format!("srt-opt-{mode:?}"), label, active).on_click(
                                cx.listener(move |v, _, _, cx| {
                                    v.sort_mode = mode;
                                    v.dismiss_popups();
                                    cx.notify();
                                }),
                            ),
                        );
                    }
                }
                FilterSubmenu::Status => {
                    for (filter, label) in [
                        (AgentFilter::All, self.tr(Key::All)),
                        (AgentFilter::Attention, self.tr(Key::Attention)),
                        (AgentFilter::Waiting, self.tr(Key::BlockedLabel)),
                        (AgentFilter::Failed, self.tr(Key::Error)),
                        (AgentFilter::UnreadDone, self.tr(Key::UnreadDone)),
                    ] {
                        let active = self.filter == filter;
                        submenu = submenu.child(
                            opt_row(format!("flt-opt-{filter:?}"), label, active).on_click(
                                cx.listener(move |v, _, _, cx| {
                                    v.filter = filter;
                                    v.dismiss_popups();
                                    cx.notify();
                                }),
                            ),
                        );
                    }
                }
            }
            layer = layer.child(submenu);
        }
        layer.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submenu_position_flips_left_near_viewport_edge() {
        let (x, y, right) = submenu_origin(120.0, 224.0, 96.0, 176.0, 160.0, 1280.0, 720.0);
        assert!(right);
        assert!((x - 342.0).abs() < 0.5);
        assert!((y - 92.0).abs() < 0.5);

        let (fx, _, fright) = submenu_origin(980.0, 224.0, 96.0, 176.0, 160.0, 1200.0, 720.0);
        assert!(!fright);
        assert!(fx < 980.0);
    }

    #[test]
    fn safe_triangle_protects_diagonal_move_and_mirrors_left() {
        // Right-open submenu at x=340..516, y=90..250.
        let sub_r = (340.0, 90.0, 176.0, 160.0);
        let anchor_r = (260.0, 106.0);
        // Diagonal move toward lower half of submenu stays protected.
        assert!(in_safe_corridor((310.0, 160.0), anchor_r, sub_r, true));
        // Straight-down move onto sibling row escapes the triangle.
        assert!(!in_safe_corridor((260.0, 145.0), anchor_r, sub_r, true));
        // Bridge right at submenu edge stays protected.
        assert!(in_safe_corridor((336.0, 120.0), anchor_r, sub_r, true));

        // Left-flipped submenu at x=120..296, y=90..250.
        let sub_l = (120.0, 90.0, 176.0, 160.0);
        let anchor_l = (360.0, 106.0);
        assert!(in_safe_corridor((318.0, 160.0), anchor_l, sub_l, false));
        assert!(!in_safe_corridor((360.0, 145.0), anchor_l, sub_l, false));
        assert!(in_safe_corridor((300.0, 130.0), anchor_l, sub_l, false));
    }
}
