//! Compact numeric input with unit label, horizontal scrub grip (`↔`),
//! direct text editing, and a flush-right `▲▼` stepper built purely on
//! `ely-gpui-component` primitives (zero changes to the read-only Ely dep).
use crate::{
    theme::ThemeTokens,
    ui_tokens::{RADIUS_CTRL, TEXT_MD, TEXT_SM},
};
use ely_gpui_component::{
    forms::TextInput,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize},
};
use gpui::{
    AnyElement, App, CursorStyle, ElementId, Focusable, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder, px, rgb,
};
use std::rc::Rc;

pub(super) struct NumberUnitConfig {
    pub id: &'static str,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub precision: usize,
    pub unit: &'static str,
}

pub(super) fn clamp_and_round(raw: f64, min: f64, max: f64, precision: usize) -> f64 {
    let clamped = raw.clamp(min, max);
    let factor = 10_f64.powi(precision as i32);
    (clamped * factor).round() / factor
}

pub(super) fn format_num(value: f64, precision: usize) -> String {
    format!("{value:.precision$}")
}

pub(super) fn parse_num(text: &str, min: f64, max: f64, precision: usize) -> Option<f64> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return None;
    }
    let parsed: f64 = cleaned.parse().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    Some(clamp_and_round(parsed, min, max, precision))
}

#[derive(Clone, Copy)]
struct DragState {
    start_x: f32,
    start_val: f64,
}

pub(super) fn number_unit_input(
    cfg: NumberUnitConfig,
    theme: ThemeTokens,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let on_change = Rc::new(on_change);
    let key = ElementId::from(cfg.id);
    let palette = cx.theme().colors.clone();
    let min = cfg.min;
    let max = cfg.max;
    let step = cfg.step;
    let precision = cfg.precision;
    let current = clamp_and_round(cfg.value, min, max, precision);
    let formatted = format_num(current, precision);

    let drag_state =
        window.use_keyed_state((key.clone(), "drag"), cx, |_, _| Option::<DragState>::None);
    let last_synced = window.use_keyed_state((key.clone(), "synced"), cx, |_, _| formatted.clone());
    let text_input = window.use_keyed_state((key.clone(), "input"), cx, |window, cx| {
        let mut ti = TextInput::new(window, cx);
        ti.set_text(formatted.clone(), cx);
        ti
    });

    // Keep displayed text synchronized when value changes via external actions, grip, or stepper.
    if drag_state.read(cx).is_none()
        && !text_input.read(cx).focus_handle(cx).is_focused(window)
        && *last_synced.read(cx) != formatted
    {
        text_input.update(cx, |ti, cx| ti.set_text(formatted.clone(), cx));
        last_synced.update(cx, |s, _| *s = formatted.clone());
    }

    let focused = text_input.read(cx).focus_handle(cx).is_focused(window);
    let border_col = if focused {
        rgb(theme.accent_primary)
    } else {
        palette.border.into()
    };

    // Observe text commits / manual typing.
    let commit_cb = on_change.clone();
    let commit_synced = last_synced.clone();
    let ti_commit = text_input.clone();
    let commit = Rc::new(move |window: &mut Window, cx: &mut App| {
        let raw = ti_commit.read(cx).text().to_owned();
        if let Some(val) = parse_num(&raw, min, max, precision) {
            let next_str = format_num(val, precision);
            commit_synced.update(cx, |s, _| *s = next_str.clone());
            ti_commit.update(cx, |ti, cx| ti.set_text(next_str, cx));
            commit_cb(val, window, cx);
        } else {
            let restore = commit_synced.read(cx).clone();
            ti_commit.update(cx, |ti, cx| ti.set_text(restore, cx));
        }
    });

    let step_up_cb = on_change.clone();
    let step_up_ti = text_input.clone();
    let step_up_sync = last_synced.clone();
    let step_dn_cb = on_change.clone();
    let step_dn_ti = text_input.clone();
    let step_dn_sync = last_synced.clone();

    let grip_down = drag_state.clone();
    let grip_move = drag_state.clone();
    let grip_up = drag_state.clone();
    let grip_out = drag_state;
    let grip_cb = on_change;
    let grip_ti = text_input.clone();
    let grip_sync = last_synced;
    let at_max = current >= max - 1e-6;
    let at_min = current <= min + 1e-6;
    let key_commit = commit.clone();
    let key_up = step_up_cb.clone();
    let key_dn = step_dn_cb.clone();

    div()
        .id(key.clone())
        .w(px(152.))
        .h(px(30.))
        .flex()
        .items_center()
        .rounded(px(RADIUS_CTRL))
        .border_1()
        .border_color(border_col)
        .bg(palette.sunken)
        .overflow_hidden()
        .on_mouse_move(move |e: &MouseMoveEvent, window, cx| {
            let Some(st) = *grip_move.read(cx) else {
                return;
            };
            if e.pressed_button != Some(MouseButton::Left) {
                grip_move.update(cx, |s, _| *s = None);
                return;
            }
            let dx = f32::from(e.position.x) - st.start_x;
            let steps = (dx / 6.0).round() as f64;
            let next = clamp_and_round(st.start_val + steps * step, min, max, precision);
            let next_str = format_num(next, precision);
            if *grip_sync.read(cx) != next_str {
                grip_sync.update(cx, |s, _| *s = next_str.clone());
                grip_ti.update(cx, |ti, cx| ti.set_text(next_str, cx));
                grip_cb(next, window, cx);
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            grip_up.update(cx, |s, _| *s = None);
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            grip_out.update(cx, |s, _| *s = None);
        })
        // Left horizontal scrub grip (`↔`).
        .child(
            div()
                .id((key.clone(), "grip"))
                .w(px(22.))
                .h_full()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(|s| s.bg(palette.hover))
                .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    grip_down.update(cx, |s, _| {
                        *s = Some(DragState {
                            start_x: f32::from(e.position.x),
                            start_val: current,
                        });
                    });
                })
                .child(
                    Icon::new(IconName::ChevronsLeftRight)
                        .size(IconSize::Xs)
                        .color(rgb(theme.text_secondary)),
                ),
        )
        // Spacious middle input area so `14`, `13.5`, `1.42` never clip.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_1()
                .text_size(px(TEXT_MD))
                .text_color(rgb(theme.text_primary))
                .on_key_down(move |e, window, cx| match e.keystroke.key.as_str() {
                    "enter" => {
                        key_commit(window, cx);
                        cx.stop_propagation();
                    }
                    "up" => {
                        let next = clamp_and_round(current + step, min, max, precision);
                        key_up(next, window, cx);
                        cx.stop_propagation();
                    }
                    "down" => {
                        let next = clamp_and_round(current - step, min, max, precision);
                        key_dn(next, window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                })
                .child(text_input),
        )
        // Compact right-aligned unit label.
        .child(
            div()
                .flex_none()
                .pr_1p5()
                .text_size(px(TEXT_SM))
                .text_color(rgb(theme.text_secondary))
                .child(cfg.unit),
        )
        // Flush-right stacked `▲▼` stepper (outer `overflow_hidden` clips cleanly).
        .child(
            div()
                .w(px(22.))
                .h_full()
                .flex_none()
                .border_l_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .id((key.clone(), "inc"))
                        .flex_1()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .border_b_1()
                        .border_color(palette.border)
                        .when(at_max, |d| d.opacity(0.35))
                        .when(!at_max, |d| d.hover(|s| s.bg(palette.hover)))
                        .on_click(move |_, window, cx| {
                            if !at_max {
                                let next = clamp_and_round(current + step, min, max, precision);
                                let next_str = format_num(next, precision);
                                step_up_sync.update(cx, |s, _| *s = next_str.clone());
                                step_up_ti.update(cx, |ti, cx| ti.set_text(next_str, cx));
                                step_up_cb(next, window, cx);
                            }
                        })
                        .child(
                            Icon::new(IconName::ChevronUp)
                                .size(IconSize::Xs)
                                .color(rgb(theme.text_secondary)),
                        ),
                )
                .child(
                    div()
                        .id((key, "dec"))
                        .flex_1()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(at_min, |d| d.opacity(0.35))
                        .when(!at_min, |d| d.hover(|s| s.bg(palette.hover)))
                        .on_click(move |_, window, cx| {
                            if !at_min {
                                let next = clamp_and_round(current - step, min, max, precision);
                                let next_str = format_num(next, precision);
                                step_dn_sync.update(cx, |s, _| *s = next_str.clone());
                                step_dn_ti.update(cx, |ti, cx| ti.set_text(next_str, cx));
                                step_dn_cb(next, window, cx);
                            }
                        })
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(IconSize::Xs)
                                .color(rgb(theme.text_secondary)),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_rounds_parses_and_formats_precisely() {
        assert_eq!(clamp_and_round(25.4, 10.0, 22.0, 1), 22.0);
        assert_eq!(clamp_and_round(13.52, 10.0, 22.0, 1), 13.5);
        assert_eq!(clamp_and_round(1.424, 1.15, 1.85, 2), 1.42);
        assert_eq!(format_num(14.0, 0), "14");
        assert_eq!(format_num(13.5, 1), "13.5");
        assert_eq!(format_num(1.42, 2), "1.42");
        assert_eq!(parse_num(" 15.5 ", 10.0, 22.0, 1), Some(15.5));
        assert_eq!(parse_num("abc", 10.0, 22.0, 1), None);
        assert_eq!(parse_num("99", 10.0, 22.0, 1), Some(22.0));
    }
}
