//! Unified Arke-proportioned window controls (32×32px, 8px radius, 2px gap)
//! inside a 44px custom title bar, with maximized edge hitboxes (Fitts's law)
//! and Arke-matched edge hover painting.
use crate::{
    theme::{LayeredGlass, ThemeTokens},
    ui_tokens::RADIUS_CTRL,
};
use ely_gpui_component::{
    primitives::{Icon, IconName, Tooltip},
    theme::IconSize,
};
use gpui::{
    App, Bounds, DispatchPhase, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent,
    ParentElement, Pixels, StatefulInteractiveElement, Styled, Window, WindowControlArea, canvas,
    div, fill, point, prelude::FluentBuilder, px, rgb,
};
use std::{
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};

pub const TITLEBAR_H: f32 = 44.0;
pub const TITLEBAR_BTN: f32 = 32.0;

pub type CloseHandler = Rc<dyn Fn(&mut Window, &mut App)>;

// Separate edge-hover flags so main and settings windows never interfere with each other.
static MAIN_CLOSE_EDGE_HOVER: AtomicBool = AtomicBool::new(false);
static SETTINGS_CLOSE_EDGE_HOVER: AtomicBool = AtomicBool::new(false);

fn close_edge_flag(id_prefix: &'static str) -> &'static AtomicBool {
    if id_prefix.starts_with("settings") {
        &SETTINGS_CLOSE_EDGE_HOVER
    } else {
        &MAIN_CLOSE_EDGE_HOVER
    }
}

fn edge_hitbox(
    button: Bounds<Pixels>,
    viewport_w: Pixels,
    maximized: bool,
    is_close: bool,
) -> Option<Bounds<Pixels>> {
    if !maximized || button.top() > px(16.) {
        return None;
    }
    let right = if is_close && viewport_w - button.right() <= px(16.) {
        viewport_w
    } else {
        button.right() + px(2.)
    };
    Some(Bounds::from_corners(
        point(button.left(), px(0.)),
        point(right, button.bottom()),
    ))
}

fn native_caption(area: WindowControlArea) -> bool {
    // Only maximize needs a Windows non-client hit for Snap Layouts.
    !cfg!(windows) && matches!(area, WindowControlArea::Min)
        || matches!(area, WindowControlArea::Max)
}

fn edge_area(
    id_prefix: &'static str,
    area: WindowControlArea,
    is_close: bool,
    hover_bg: gpui::Rgba,
    on_close: CloseHandler,
) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            edge_hitbox(
                bounds,
                window.viewport_size().width,
                window.is_maximized(),
                is_close,
            )
            .map(|b| {
                (
                    bounds,
                    window.insert_hitbox(b, gpui::HitboxBehavior::Normal),
                )
            })
        },
        move |_, hit, window, _| {
            let Some((button, hitbox)) = hit else {
                if is_close {
                    close_edge_flag(id_prefix).store(false, Ordering::Relaxed);
                }
                return;
            };
            let in_edge = hitbox.is_hovered(window) && !button.contains(&window.mouse_position());
            if is_close {
                close_edge_flag(id_prefix).store(in_edge, Ordering::Relaxed);
            }
            if in_edge {
                window.paint_quad(fill(button, hover_bg).corner_radii(px(RADIUS_CTRL)));
            }
            if native_caption(area) {
                window.insert_window_control_hitbox(area, hitbox.clone());
            }
            let hitbox_move = hitbox.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble {
                    let now_edge = hitbox_move.is_hovered(window)
                        && !button.contains(&window.mouse_position());
                    if now_edge != in_edge {
                        if is_close {
                            close_edge_flag(id_prefix).store(now_edge, Ordering::Relaxed);
                        }
                        window.refresh();
                    }
                }
            });
            if !native_caption(area) {
                let close_edge = on_close.clone();
                window.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && e.button == MouseButton::Left
                        && hitbox.is_hovered(window)
                        && !button.contains(&e.position)
                    {
                        if is_close {
                            close_edge(window, cx);
                        } else {
                            window.minimize_window();
                        }
                        cx.stop_propagation();
                    }
                });
            }
        },
    )
    .absolute()
    .inset_0()
}

pub fn window_controls(
    id_prefix: &'static str,
    theme: ThemeTokens,
    glass: LayeredGlass,
    maximized: bool,
    labels: [&'static str; 3],
    on_close: CloseHandler,
) -> impl IntoElement {
    let close_hover_bg = rgb(0xC42B1C);
    let close_hover_fg = 0xFFFFFF;
    let close_edge_on = close_edge_flag(id_prefix).load(Ordering::Relaxed);
    let max_icon = if maximized {
        IconName::Copy
    } else {
        IconName::Square
    };
    let specs = [
        (
            "min",
            IconName::Minus,
            WindowControlArea::Min,
            false,
            labels[0],
        ),
        ("max", max_icon, WindowControlArea::Max, false, labels[1]),
        (
            "close",
            IconName::X,
            WindowControlArea::Close,
            true,
            labels[2],
        ),
    ];

    div()
        .id(id_prefix)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .occlude()
        .children(
            specs
                .into_iter()
                .map(|(suffix, icon, area, is_close, tip)| {
                    let close_cb = on_close.clone();
                    let btn_id = format!("{id_prefix}-{suffix}");
                    let grp_name = btn_id.clone();
                    let hover_bg = if is_close {
                        close_hover_bg
                    } else {
                        glass.hover_overlay(theme)
                    };
                    let icon_base = if is_close && close_edge_on {
                        close_hover_fg
                    } else {
                        theme.text_secondary
                    };
                    let close_edge_cb = on_close.clone();
                    div()
                        .id(btn_id)
                        .group(grp_name.clone())
                        .relative()
                        .size(px(TITLEBAR_BTN))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_CTRL))
                        .cursor_pointer()
                        .tooltip(Tooltip::text(tip))
                        .when(native_caption(area), |d| d.window_control_area(area))
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(move |_, window, cx| match area {
                            WindowControlArea::Min => window.minimize_window(),
                            WindowControlArea::Max => window.zoom_window(),
                            WindowControlArea::Close => close_cb(window, cx),
                            WindowControlArea::Drag => {}
                        })
                        .child(edge_area(
                            id_prefix,
                            area,
                            is_close,
                            hover_bg,
                            close_edge_cb,
                        ))
                        .child(
                            Icon::new(icon)
                                .size(IconSize::Sm)
                                .color(rgb(icon_base))
                                .group_hover_color(
                                    grp_name,
                                    rgb(if is_close {
                                        close_hover_fg
                                    } else {
                                        theme.text_primary
                                    }),
                                ),
                        )
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    #[cfg(windows)]
    fn only_maximize_uses_native_caption_hit_testing() {
        assert!(!native_caption(WindowControlArea::Min));
        assert!(!native_caption(WindowControlArea::Close));
        assert!(native_caption(WindowControlArea::Max));
    }

    #[test]
    fn edge_hitbox_stretches_top_and_right_corner_only_when_maximized() {
        let btn = Bounds::new(point(px(1400.), px(6.)), size(px(32.), px(32.)));
        assert!(edge_hitbox(btn, px(1440.), false, true).is_none());
        let close_hit = edge_hitbox(btn, px(1440.), true, true).unwrap();
        assert_eq!(close_hit.top(), px(0.));
        assert_eq!(close_hit.right(), px(1440.));
        let max_btn = Bounds::new(point(px(1366.), px(6.)), size(px(32.), px(32.)));
        let max_hit = edge_hitbox(max_btn, px(1440.), true, false).unwrap();
        assert_eq!(max_hit.top(), px(0.));
        assert_eq!(max_hit.right(), px(1400.));
    }
}
