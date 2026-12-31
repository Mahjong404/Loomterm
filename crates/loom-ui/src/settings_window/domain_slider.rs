//! Mantine-style Domain slider with crisp 45° diagonal grey-white hatch stripes
//! for locked values below `domain_min`, no cluttered bottom text ticks, and
//! zero layout-shift touch-floor feedback (amber readout + tooltip).
use crate::{theme::ThemeTokens, ui_tokens::TEXT_MD};
use ely_gpui_component::primitives::Tooltip;
use gpui::{
    App, AppContext, Bounds, Div, DragMoveEvent, ElementId, EmptyView, EntityId,
    InteractiveElement, MouseButton, MouseDownEvent, ParentElement, PathBuilder, Pixels,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
    relative, rgb, rgba,
};
use std::rc::Rc;

const TRACK_W: f32 = 168.0;
const TRACK_H: f32 = 7.0;
const THUMB_SIZE: f32 = 14.0;

pub(crate) struct DomainSliderConfig {
    pub id: &'static str,
    pub visual_min: f32,
    pub visual_max: f32,
    pub domain_min: f32,
    pub domain_max: f32,
    pub step: f32,
    pub value: f32,
    pub readout: String,
    pub limit_notice: Option<&'static str>,
}

fn clamp_and_snap(
    x: f32,
    bounds: Bounds<Pixels>,
    cfg_min: f32,
    cfg_max: f32,
    d_min: f32,
    d_max: f32,
    step: f32,
) -> f32 {
    let w = f32::from(bounds.size.width).max(1.0);
    let frac = ((x - f32::from(bounds.left())) / w).clamp(0.0, 1.0);
    let raw = cfg_min + frac * (cfg_max - cfg_min);
    let snapped = if step > 0.0 {
        (raw / step).round() * step
    } else {
        raw
    };
    snapped.clamp(d_min, d_max)
}

#[derive(Clone)]
struct SliderDrag(EntityId);

// Inset the stripe endpoints by half the stroke width along the rounded cap.
fn stripe_start(x: f32, h: f32) -> f32 {
    let r = h * 0.5;
    if x >= r {
        return 0.;
    }
    let inset = (r - 1.).max(0.);
    r - x * 0.5 - (inset * inset * 0.5 - x * x * 0.25).max(0.).sqrt()
}

fn hatch_canvas(is_dark: bool) -> impl gpui::IntoElement {
    let stripe_color = if is_dark {
        rgba(0xFFFFFF2E)
    } else {
        rgba(0x181C2626)
    };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 1.0 || h <= 1.0 {
                return;
            }
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let step = 6.5;
            let mut x = 0.;
            while x < w + h {
                let mut pb = PathBuilder::stroke(px(2.0));
                let inset = stripe_start(x, h);
                pb.move_to(point(px(x0 + x + inset), px(y0 + h - inset)));
                pb.line_to(point(px(x0 + x + h), px(y0)));
                if let Ok(path) = pb.build() {
                    window.paint_path(path, stripe_color);
                }
                x += step;
            }
        },
    )
    .size_full()
}

pub(crate) fn domain_slider(
    cfg: DomainSliderConfig,
    theme: ThemeTokens,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let span = (cfg.visual_max - cfg.visual_min).max(0.0001);
    let pct_of = |v: f32| ((v - cfg.visual_min) / span).clamp(0.0, 1.0);
    let start_f = pct_of(cfg.domain_min);
    let val_f = pct_of(cfg.value.clamp(cfg.domain_min, cfg.domain_max));
    let has_disabled = cfg.domain_min > cfg.visual_min + 0.0001;
    let at_floor = has_disabled && cfg.value <= cfg.domain_min + cfg.step * 0.25;

    let base_id = ElementId::from(cfg.id);
    let measured = window.use_keyed_state((base_id.clone(), "bounds"), cx, |_, _| {
        Bounds::<Pixels>::default()
    });
    let owner = measured.entity_id();

    let on_change = Rc::new(on_change);
    let cb_down = on_change.clone();
    let cb_move = on_change;
    let m_canvas = measured.clone();
    let m_down = measured.clone();
    let m_move = measured;

    let (vmin, vmax, dmin, dmax, step) = (
        cfg.visual_min,
        cfg.visual_max,
        cfg.domain_min,
        cfg.domain_max,
        cfg.step,
    );

    let rail_bg = if theme.is_dark {
        rgba(0xFFFFFF1F)
    } else {
        rgba(0x181C261F)
    };
    let disabled_bg = if theme.is_dark {
        rgba(0xFFFFFF0C)
    } else {
        rgba(0x181C260E)
    };
    let sep_color = if theme.is_dark {
        rgba(0xFFFFFF44)
    } else {
        rgba(0x181C2644)
    };
    let thumb_bg = if theme.is_dark { 0xF5F7FA } else { 0xFFFFFF };
    let warn_color = theme.state_blocked;

    let track = div()
        .id((base_id, "track"))
        .relative()
        .w(px(TRACK_W))
        .h(px(THUMB_SIZE + 6.0))
        .flex()
        .items_center()
        .cursor_pointer()
        .when(at_floor, |t| {
            t.when_some(cfg.limit_notice, |d, msg| d.tooltip(Tooltip::text(msg)))
        })
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
            let b = *m_down.read(cx);
            let next = clamp_and_snap(f32::from(e.position.x), b, vmin, vmax, dmin, dmax, step);
            cb_down(next, window, cx);
            cx.stop_propagation();
        })
        .on_drag(SliderDrag(owner), |_, _, _, cx| cx.new(|_| EmptyView))
        .on_drag_move(move |event: &DragMoveEvent<SliderDrag>, window, cx| {
            if event.drag(cx).0 != owner {
                return;
            }
            let b = *m_move.read(cx);
            let next = clamp_and_snap(
                f32::from(event.event.position.x),
                b,
                vmin,
                vmax,
                dmin,
                dmax,
                step,
            );
            cb_move(next, window, cx);
        })
        .child(
            canvas(
                move |bounds, _, cx| {
                    if *m_canvas.read(cx) != bounds {
                        m_canvas.update(cx, |slot, _| *slot = bounds);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(px(TRACK_H))
                .rounded_full()
                .bg(rail_bg)
                .overflow_hidden()
                .when(has_disabled, |r| {
                    r.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(relative(start_f))
                            .rounded_l(px(TRACK_H * 0.5))
                            .bg(disabled_bg)
                            .overflow_hidden()
                            .border_r_1()
                            .border_color(sep_color)
                            .child(hatch_canvas(theme.is_dark)),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .left(relative(start_f))
                        .w(relative((val_f - start_f).max(0.0)))
                        .top_0()
                        .bottom_0()
                        .rounded_full()
                        .bg(rgb(theme.accent_primary)),
                ),
        )
        .child(
            div()
                .absolute()
                .top(px(3.0))
                .left(px(val_f * TRACK_W - THUMB_SIZE * 0.5))
                .size(px(THUMB_SIZE))
                .rounded_full()
                .bg(rgb(thumb_bg))
                .border_2()
                .border_color(rgb(if at_floor {
                    warn_color
                } else {
                    theme.accent_primary
                }))
                .shadow_sm(),
        );

    let readout = div()
        .id((ElementId::from(cfg.id), "val"))
        .w(px(46.))
        .flex()
        .justify_end()
        .text_size(px(TEXT_MD))
        .text_color(rgb(if at_floor {
            warn_color
        } else {
            theme.text_primary
        }))
        .when(at_floor, |d| {
            d.when_some(cfg.limit_notice, |el, msg| el.tooltip(Tooltip::text(msg)))
        })
        .child(cfg.readout);

    div()
        .flex()
        .items_center()
        .gap_2p5()
        .child(track)
        .child(readout)
}

#[test]
fn stripe_cap_and_drag_bounds() {
    let inset = stripe_start(0., TRACK_H);
    assert!(inset > 1. && inset < TRACK_H * 0.5);
    let bounds = Bounds::new(point(px(5.), px(10.)), gpui::size(px(100.), px(20.)));
    let value = |x| clamp_and_snap(x, bounds, 0., 100., 40., 100., 1.);
    assert_eq!(value(-90.), 40.);
    assert_eq!(value(91.), 86.);
    assert_eq!(value(200.), 100.);
}
