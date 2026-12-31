//! ELYTerminal#130-style thin draggable terminal scrollbar:
//! 2px hugging the right edge at rest, expanding to 6px on hover/drag,
//! hidden when there is no meaningful scrollback (`history_size == 0` or
//! single spurious line while already at live tail).
use crate::{Command, TerminalInput, ThemeTokens, theme::with_alpha};
use gpui::{
    AnyElement, AppContext, Bounds, Context, DragMoveEvent, ElementId, EmptyView, EntityId,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Pixels, StatefulInteractiveElement, Styled, Window, canvas, div, px, relative,
};
use std::{cell::Cell, rc::Rc};

struct ScrollbarDrag {
    owner: EntityId,
    grab_offset_px: Rc<Cell<Option<f32>>>,
}

const PAD_V: f32 = 8.0;

pub(super) fn should_show_scrollbar(history_size: usize, offset: usize, lines: usize) -> bool {
    if lines == 0 || history_size == 0 {
        return false;
    }
    // Suppress 1–2 spurious lines pushed into scrollback by ConPTY initial resize when at tail.
    !(offset == 0 && history_size <= 2)
}

pub(super) fn thumb_metrics(history_size: usize, offset: usize, lines: usize) -> (f32, f32) {
    let total = history_size + lines;
    let ratio = (lines as f32 / total as f32).clamp(0.06, 0.90);
    let from_top = history_size.saturating_sub(offset) as f32 / history_size.max(1) as f32;
    let thumb_frac = ratio;
    let top_frac = from_top * (1.0 - thumb_frac);
    (top_frac, thumb_frac)
}

/// Converts a pointer position within the track to a scrollback offset using
/// the effective thumb travel (`track_h - thumb_h`) and grab offset inside the thumb.
pub(super) fn offset_from_pointer(
    pointer_y: f32,
    track_top: f32,
    track_h: f32,
    thumb_frac: f32,
    grab_offset_px: f32,
    history_size: usize,
) -> usize {
    let track_h = track_h.max(1.0);
    let thumb_h = (thumb_frac * track_h).clamp(1.0, track_h);
    let travel = (track_h - thumb_h).max(0.0);
    if travel <= 0.5 || history_size == 0 {
        return 0;
    }
    let thumb_top = (pointer_y - track_top - grab_offset_px).clamp(0.0, travel);
    let from_top = (thumb_top / travel).clamp(0.0, 1.0);
    ((1.0 - from_top) * history_size as f32).round() as usize
}

/// Returns the grab offset inside the thumb when clicking on the thumb itself,
/// or centers the thumb under the cursor when clicking on the empty track.
pub(super) fn initial_grab_offset(
    pointer_y: f32,
    track_top: f32,
    track_h: f32,
    top_frac: f32,
    thumb_frac: f32,
) -> f32 {
    let track_h = track_h.max(1.0);
    let thumb_top = top_frac * track_h;
    let thumb_h = (thumb_frac * track_h).clamp(1.0, track_h);
    let rel = pointer_y - track_top;
    if rel >= thumb_top && rel <= thumb_top + thumb_h {
        rel - thumb_top
    } else {
        thumb_h * 0.5
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scrollbar(
    target: String,
    history_size: usize,
    offset: usize,
    lines: usize,
    theme: ThemeTokens,
    send: crate::Dispatch,
    window: &mut Window,
    cx: &mut Context<crate::WorkspaceView>,
) -> Option<AnyElement> {
    if !should_show_scrollbar(history_size, offset, lines) {
        return None;
    }
    let (top_frac, thumb_frac) = thumb_metrics(history_size, offset, lines);
    let thumb_h = thumb_frac * 100.0;
    let top_pct = top_frac * 100.0;

    let key = ElementId::from(format!("term-scroll-{target}"));
    let track_bounds = window.use_keyed_state((key.clone(), "bounds"), cx, |_, _| {
        Bounds::<Pixels>::default()
    });
    let drag_owner = window
        .use_keyed_state((key.clone(), "drag-owner"), cx, |_, _| ())
        .entity_id();
    let hover_state = window.use_keyed_state((key.clone(), "hover"), cx, |_, _| false);
    let hover_anim = window.use_keyed_state((key.clone(), "anim"), cx, |_, _| {
        crate::ui_tokens::AnimatedToggle::new(false, 130)
    });

    let b_canvas = track_bounds.clone();
    let b_down = track_bounds.clone();
    let b_drag = track_bounds;
    let h_set = hover_state.clone();
    let is_dragging = cx.has_active_drag();
    let is_hovered = *hover_state.read(cx);
    let animate = !cx.reduce_motion() && window.is_window_active();
    let (expand_p, animating) = hover_anim.update(cx, |a, _| {
        a.set(is_dragging || is_hovered, animate);
        a.sample(animate)
    });
    if animating {
        window.request_animation_frame();
    }

    let t_down = target.clone();
    let t_drag = target;
    let s_down = send.clone();
    let s_drag = send;

    let thumb_w = 2.0 + 4.0 * expand_p;
    let thumb_alpha = 0.22 + 0.34 * expand_p;
    let thumb_col = with_alpha(theme.text_primary, thumb_alpha);

    Some(
        div()
            .id(key)
            .absolute()
            .top(px(PAD_V))
            .bottom(px(PAD_V))
            .right(px(1.))
            .w(px(16.))
            .cursor_pointer()
            .flex()
            .flex_col()
            .items_end()
            .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                let b = *b_down.read(cx);
                let track_top = f32::from(b.origin.y);
                let track_h = f32::from(b.size.height).max(1.0);
                let py = f32::from(e.position.y);
                let grab = initial_grab_offset(py, track_top, track_h, top_frac, thumb_frac);
                let next_offset =
                    offset_from_pointer(py, track_top, track_h, thumb_frac, grab, history_size);
                s_down.send(Command::Input(
                    t_down.clone(),
                    TerminalInput::ScrollAbsolute(next_offset),
                ));
                cx.stop_propagation();
            })
            .on_drag(
                ScrollbarDrag {
                    owner: drag_owner,
                    grab_offset_px: Rc::new(Cell::new(None)),
                },
                |drag, _, _, cx| {
                    drag.grab_offset_px.set(None);
                    cx.new(|_| EmptyView)
                },
            )
            .on_drag_move::<ScrollbarDrag>(move |event: &DragMoveEvent<ScrollbarDrag>, _, cx| {
                let drag = event.drag(cx);
                if drag.owner != drag_owner {
                    return;
                }
                let b = *b_drag.read(cx);
                let track_top = f32::from(b.origin.y);
                let track_h = f32::from(b.size.height).max(1.0);
                let py = f32::from(event.event.position.y);
                let grab = drag.grab_offset_px.get().unwrap_or_else(|| {
                    let initial = initial_grab_offset(py, track_top, track_h, top_frac, thumb_frac);
                    drag.grab_offset_px.set(Some(initial));
                    initial
                });
                let next_offset =
                    offset_from_pointer(py, track_top, track_h, thumb_frac, grab, history_size);
                s_drag.send(Command::Input(
                    t_drag.clone(),
                    TerminalInput::ScrollAbsolute(next_offset),
                ));
            })
            .child(
                canvas(
                    move |bounds, window, cx| {
                        if *b_canvas.read(cx) != bounds {
                            b_canvas.update(cx, |slot, _| *slot = bounds);
                        }
                        window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
                    },
                    move |_, hitbox, window, cx| {
                        let now_hovered = hitbox.is_hovered(window);
                        if *h_set.read(cx) != now_hovered {
                            h_set.update(cx, |slot, _| *slot = now_hovered);
                            window.refresh();
                        }
                        let h_ev = h_set.clone();
                        let prev = now_hovered;
                        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Bubble {
                                let cur = hitbox.is_hovered(window);
                                if cur != prev {
                                    h_ev.update(cx, |slot, _| *slot = cur);
                                    window.refresh();
                                }
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(div().flex_shrink_0().h(relative(top_pct / 100.0)))
            .child(
                div()
                    .w(px(thumb_w))
                    .h(relative(thumb_h / 100.0))
                    .mr(px(1.))
                    .rounded_full()
                    .bg(thumb_col),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_on_empty_or_spurious_tail_lines() {
        assert!(!should_show_scrollbar(0, 0, 24));
        assert!(!should_show_scrollbar(1, 0, 24));
        assert!(!should_show_scrollbar(2, 0, 24));
        assert!(should_show_scrollbar(3, 0, 24));
        assert!(should_show_scrollbar(1, 1, 24));
        assert!(should_show_scrollbar(50, 0, 24));
    }

    #[test]
    fn pressing_bottom_thumb_center_keeps_offset_zero_and_endpoints_exact() {
        // history=100, lines=100 => thumb is 50% tall sitting at [50..100] of a 200px track.
        let (top_frac, thumb_frac) = thumb_metrics(100, 0, 100);
        assert!((top_frac - 0.5).abs() < 1e-4);
        assert!((thumb_frac - 0.5).abs() < 1e-4);
        let grab = initial_grab_offset(150.0, 0.0, 200.0, top_frac, thumb_frac);
        assert!((grab - 50.0).abs() < 1e-4);
        // Pressing at center (y=150) without moving must stay at offset 0 (not jump to 25).
        assert_eq!(
            offset_from_pointer(150.0, 0.0, 200.0, thumb_frac, grab, 100),
            0
        );
        // Dragging to top endpoint hits history_size (100); midpoint hits 50.
        assert_eq!(
            offset_from_pointer(50.0, 0.0, 200.0, thumb_frac, grab, 100),
            100
        );
        assert_eq!(
            offset_from_pointer(100.0, 0.0, 200.0, thumb_frac, grab, 100),
            50
        );
    }
}
