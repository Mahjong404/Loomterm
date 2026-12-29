//! Thin auto-fading terminal scrollbar driven by `history_size / offset / lines`.
use crate::{Command, TerminalInput, ThemeTokens, theme::with_alpha};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Styled, div, px,
};

pub(super) fn scrollbar(
    target: String,
    history_size: usize,
    offset: usize,
    lines: usize,
    theme: ThemeTokens,
    send: crate::Dispatch,
    cx: &mut Context<crate::WorkspaceView>,
) -> Option<AnyElement> {
    if history_size == 0 || lines == 0 {
        return None;
    }
    let total = history_size + lines;
    let ratio = (lines as f32 / total as f32).clamp(0.06, 0.92);
    // Offset 0 = bottom (live tail). Offset == history_size = top.
    let from_top = (history_size.saturating_sub(offset)) as f32 / history_size.max(1) as f32;
    let thumb_h = (ratio * 100.0).clamp(6.0, 92.0);
    let top_pct = from_top * (100.0 - thumb_h);
    let target_click = target.clone();
    let send_click = send;
    Some(
        div()
            .id(format!("term-scroll-{target}"))
            .absolute()
            .top(px(8.))
            .bottom(px(8.))
            .right(px(4.))
            .w(px(8.))
            .cursor_pointer()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, e: &MouseDownEvent, window, cx| {
                    let (top, height) = view
                        .ime
                        .last_grid_bounds
                        .get(&target_click)
                        .map_or((0.0, f32::from(window.viewport_size().height)), |b| {
                            (f32::from(b.origin.y), f32::from(b.size.height))
                        });
                    let frac = ((f32::from(e.position.y) - top) / height.max(1.0)).clamp(0.0, 1.0);
                    let new_offset = ((1.0 - frac) * history_size as f32).round() as usize;
                    send_click.send(Command::Input(
                        target_click.clone(),
                        TerminalInput::ScrollAbsolute(new_offset),
                    ));
                    cx.stop_propagation();
                }),
            )
            .child(div().flex_shrink_0().h(gpui::relative(top_pct / 100.0)))
            .child(
                div()
                    .w(px(5.))
                    .ml(px(1.5))
                    .h(gpui::relative(thumb_h / 100.0))
                    .rounded_full()
                    .bg(with_alpha(theme.text_secondary, 0.42))
                    .hover(move |s| s.bg(with_alpha(theme.accent_primary, 0.78))),
            )
            .into_any_element(),
    )
}
