//! Five selectable, pill-free, animated Agent status indicator styles with
//! smooth state-to-state transitions (gated by reduced motion / window focus).
use crate::{
    theme::{AgentStatusStyle, ThemeTokens},
    ui_tokens::{STATUS_SWAP_MS, spring_soft},
};
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Div, Hsla, IntoElement, ParentElement,
    PathBuilder, Pixels, Point, Styled, Window, canvas, div, fill, point, px, rgb, size,
};
use loom_core::{AgentFact, AgentStateRecord};
use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

pub fn fact_color(fact: AgentFact, theme: ThemeTokens) -> u32 {
    match fact {
        AgentFact::Working => theme.state_working,
        AgentFact::Blocked => theme.state_blocked,
        AgentFact::Error => theme.state_error,
        AgentFact::Done => theme.state_done,
        AgentFact::Idle | AgentFact::Unknown => theme.text_secondary,
    }
}

/// Renders the left-side indicator element (returns empty for `StatusRail`,
/// which paints a 3.5px vertical rail via `status_rail`).
pub fn indicator(
    style: AgentStatusStyle,
    record: Option<&AgentStateRecord>,
    theme: ThemeTokens,
    animating: bool,
    started: Instant,
) -> Option<AnyElement> {
    if style == AgentStatusStyle::StatusRail {
        return None;
    }
    let fact = record.map_or(AgentFact::Idle, |r| r.fact);
    let color: Hsla = rgb(fact_color(fact, theme)).into();
    let key = record.map_or_else(
        || format!("idle-{style:?}"),
        |r| {
            format!(
                "{style:?}-{}-{}-{}",
                r.session_id, r.published_epoch, fact as u8
            )
        },
    );
    let el = match style {
        AgentStatusStyle::Glyphs => glyphs(fact, color, animating, started),
        AgentStatusStyle::Lattice => dot_matrix(3, 12.0, 1.5, fact, color, animating, started),
        AgentStatusStyle::Matrix => dot_matrix(5, 16.0, 0.9, fact, color, animating, started),
        AgentStatusStyle::PulseBars => pulse_bars(fact, color, animating, started),
        AgentStatusStyle::StatusRail => unreachable!(),
    };
    let wrapped = if animating && record.is_some() {
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(el)
            .with_animation(
                key,
                Animation::new(Duration::from_millis(STATUS_SWAP_MS)),
                |d, t| {
                    let s = 0.78 + 0.22 * spring_soft(t);
                    d.opacity(t.clamp(0.0, 1.0)).mt(px(3.0 * (1.0 - s)))
                },
            )
            .into_any_element()
    } else {
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(el)
            .into_any_element()
    };
    Some(wrapped)
}

/// Renders the 3.5px vertical status rail for `AgentStatusStyle::StatusRail`.
pub fn status_rail(
    record: Option<&AgentStateRecord>,
    theme: ThemeTokens,
    animating: bool,
    started: Instant,
) -> Option<Div> {
    let fact = record.map_or(AgentFact::Idle, |r| r.fact);
    if matches!(fact, AgentFact::Idle | AgentFact::Unknown) {
        return None;
    }
    let color: Hsla = rgb(fact_color(fact, theme)).into();
    let rail = div()
        .absolute()
        .left(px(3.0))
        .top(px(6.0))
        .bottom(px(6.0))
        .w(px(3.5))
        .rounded_full()
        .overflow_hidden()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let active = animating && !cx.reduce_motion();
                    if fact == AgentFact::Working {
                        window.paint_quad(fill(bounds, color.opacity(0.28)).corner_radii(px(2.)));
                        let phase = if active {
                            window.request_animation_frame();
                            (started.elapsed().as_secs_f32() % 1.35) / 1.35
                        } else {
                            0.35
                        };
                        let seg_h = bounds.size.height * 0.48;
                        let y = bounds.top() + (bounds.size.height - seg_h) * phase;
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(bounds.left(), y),
                                    size(bounds.size.width, seg_h),
                                ),
                                color,
                            )
                            .corner_radii(px(2.)),
                        );
                    } else if fact == AgentFact::Blocked {
                        let pulse = if active {
                            window.request_animation_frame();
                            0.55 + 0.45 * (started.elapsed().as_secs_f32() * 3.8).cos().abs()
                        } else {
                            1.0
                        };
                        window.paint_quad(fill(bounds, color.opacity(pulse)).corner_radii(px(2.)));
                    } else {
                        window.paint_quad(fill(bounds, color).corner_radii(px(2.)));
                    }
                },
            )
            .size_full(),
        );
    Some(rail)
}

fn stroke_arc(
    center: Point<Pixels>,
    radius: Pixels,
    from: f32,
    sweep: f32,
    width: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    let steps = ((28.0 * sweep.abs() / TAU).ceil() as usize).max(2);
    let mut path = PathBuilder::stroke(width);
    for s in 0..=steps {
        let a = from + sweep * (s as f32 / steps as f32);
        let p = point(center.x + radius * a.cos(), center.y + radius * a.sin());
        if s == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    if let Ok(built) = path.build() {
        window.paint_path(built, color);
    }
}

fn stroke_line(
    from: Point<Pixels>,
    to: Point<Pixels>,
    width: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    let mut path = PathBuilder::stroke(width);
    path.move_to(from);
    path.line_to(to);
    if let Ok(built) = path.build() {
        window.paint_path(built, color);
    }
}

/// Default 18px bold rounded geometric line glyphs inspired by the reference video.
fn glyphs(fact: AgentFact, color: Hsla, animating: bool, started: Instant) -> Div {
    div().size(px(18.0)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let active = animating && !cx.reduce_motion();
                let c = bounds.center();
                let r = px(6.2);
                let w = px(2.0);
                match fact {
                    AgentFact::Working => {
                        let angle = if active {
                            window.request_animation_frame();
                            (started.elapsed().as_secs_f32() % 1.05) / 1.05 * TAU
                        } else {
                            0.0
                        };
                        stroke_arc(c, r, angle, TAU * 0.72, w, color, window);
                    }
                    AgentFact::Blocked => {
                        // Open ring + subtle nudging enter-arrow ("waiting for your input")
                        stroke_arc(c, r, -TAU * 0.34, TAU * 0.68, px(1.9), color, window);
                        let dx = if active {
                            window.request_animation_frame();
                            px((started.elapsed().as_secs_f32() * 5.2).sin() * 1.1)
                        } else {
                            px(0.0)
                        };
                        let left = c + point(px(-6.0) + dx, px(0.0));
                        let tip = c + point(px(1.6) + dx, px(0.0));
                        stroke_line(left, tip, px(1.9), color, window);
                        stroke_line(tip, tip + point(px(-2.8), px(-2.6)), px(1.9), color, window);
                        stroke_line(tip, tip + point(px(-2.8), px(2.6)), px(1.9), color, window);
                    }
                    AgentFact::Done => {
                        // Halo pulse + full bold ring + crisp check
                        let halo_alpha = if active {
                            window.request_animation_frame();
                            0.10 + 0.16 * (started.elapsed().as_secs_f32() * 2.8).sin().abs()
                        } else {
                            0.14
                        };
                        stroke_arc(
                            c,
                            px(7.8),
                            0.0,
                            TAU,
                            px(1.5),
                            color.opacity(halo_alpha),
                            window,
                        );
                        stroke_arc(c, r, 0.0, TAU, px(1.9), color, window);
                        let p1 = c + point(px(-2.9), px(0.2));
                        let p2 = c + point(px(-0.8), px(2.4));
                        let p3 = c + point(px(3.2), px(-2.1));
                        stroke_line(p1, p2, px(1.95), color, window);
                        stroke_line(p2, p3, px(1.95), color, window);
                    }
                    AgentFact::Error => {
                        // 8-segment dashed circle + bold center X
                        for i in 0..8 {
                            let start = i as f32 * (TAU / 8.0);
                            stroke_arc(c, r, start, TAU / 15.0, px(1.8), color, window);
                        }
                        let d = px(2.4);
                        stroke_line(c + point(-d, -d), c + point(d, d), px(1.95), color, window);
                        stroke_line(c + point(d, -d), c + point(-d, d), px(1.95), color, window);
                    }
                    AgentFact::Idle | AgentFact::Unknown => {
                        // Quiet 8-segment dashed ring
                        let quiet = color.opacity(0.62);
                        for i in 0..8 {
                            let start = i as f32 * (TAU / 8.0);
                            stroke_arc(c, r, start, TAU / 13.5, px(1.65), quiet, window);
                        }
                    }
                }
            },
        )
        .size_full(),
    )
}

/// Computes per-dot opacity for either the 3x3 (9-dot) or 5x5 (25-dot) matrix.
pub fn matrix_opacities(n: usize, fact: AgentFact, elapsed_s: f32) -> Vec<f32> {
    let mid = (n - 1) as f32 / 2.0;
    let mut out = vec![0.0_f32; n * n];
    for r in 0..n {
        for c in 0..n {
            let i = r * n + c;
            let op = match fact {
                AgentFact::Working => {
                    let dist = ((c as f32 - mid).powi(2) + (r as f32 - mid).powi(2)).sqrt();
                    let lag = if n == 3 { 0.28 } else { 0.19 };
                    let wave = 0.5 + 0.5 * (TAU * (elapsed_s / 1.2 - dist * lag)).cos();
                    0.18 + 0.82 * wave
                }
                AgentFact::Blocked => {
                    let blink = (elapsed_s * 1.4) % 1.0;
                    let dip = blink < 0.09 || (blink > 0.18 && blink < 0.27);
                    let on = if n == 3 {
                        true
                    } else {
                        // Crisp 5x5 '?' pixel glyph
                        matches!(i, 1 | 2 | 3 | 8 | 12 | 22)
                    };
                    if on {
                        if dip { 0.25 } else { 1.0 }
                    } else {
                        0.05
                    }
                }
                AgentFact::Done => {
                    let on = if n == 3 {
                        matches!(i, 3 | 7 | 5 | 2)
                    } else {
                        // Crisp 5x5 '✓' pixel glyph
                        matches!(i, 9 | 13 | 15 | 17 | 21)
                    };
                    if on { 1.0 } else { 0.05 }
                }
                AgentFact::Error => {
                    let on = if n == 3 {
                        matches!(i, 0 | 2 | 4 | 6 | 8)
                    } else {
                        // Crisp 5x5 '✕' pixel glyph
                        matches!(i, 0 | 4 | 6 | 8 | 12 | 16 | 18 | 20 | 24)
                    };
                    if on { 1.0 } else { 0.05 }
                }
                AgentFact::Idle | AgentFact::Unknown => {
                    if n == 3 {
                        if i == 4 { 0.12 } else { 0.44 }
                    } else {
                        let edge = r == 0 || r == n - 1 || c == 0 || c == n - 1;
                        let corner = (r == 0 || r == n - 1) && (c == 0 || c == n - 1);
                        if edge && !corner { 0.36 } else { 0.0 }
                    }
                }
            };
            out[i] = op;
        }
    }
    out
}

fn dot_matrix(
    n: usize,
    total_px: f32,
    gap_px: f32,
    fact: AgentFact,
    color: Hsla,
    animating: bool,
    started: Instant,
) -> Div {
    let dot_px = (total_px - gap_px * (n - 1) as f32) / n as f32;
    div().size(px(total_px)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let active = animating && !cx.reduce_motion();
                let t = if active && matches!(fact, AgentFact::Working | AgentFact::Blocked) {
                    window.request_animation_frame();
                    started.elapsed().as_secs_f32()
                } else {
                    0.0
                };
                let ops = matrix_opacities(n, fact, t);
                let step = dot_px + gap_px;
                for r in 0..n {
                    for c in 0..n {
                        let op = ops[r * n + c];
                        if op <= 0.01 {
                            continue;
                        }
                        let at = bounds.origin + point(px(c as f32 * step), px(r as f32 * step));
                        window.paint_quad(
                            fill(
                                Bounds::new(at, size(px(dot_px), px(dot_px))),
                                color.opacity(op),
                            )
                            .corner_radii(px(dot_px / 2.0)),
                        );
                    }
                }
            },
        )
        .size_full(),
    )
}

/// Original v1 Pulse Bars (dynamic 3-bar EQ, double pause bars, '!' bar+dot, stepped done).
fn pulse_bars(fact: AgentFact, color: Hsla, animating: bool, started: Instant) -> Div {
    div().w(px(14.0)).h(px(12.0)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let active = animating && !cx.reduce_motion();
                let t = if active && matches!(fact, AgentFact::Working | AgentFact::Blocked) {
                    window.request_animation_frame();
                    started.elapsed().as_secs_f32()
                } else {
                    0.0
                };
                let bw = px(2.6);
                match fact {
                    AgentFact::Working => {
                        for (i, lag) in [0.0_f32, 0.22, 0.42].into_iter().enumerate() {
                            let amp = 0.32 + 0.68 * (0.5 + 0.5 * (TAU * (t / 0.9 - lag)).sin());
                            let h = bounds.size.height * amp;
                            let x = bounds.left() + px(i as f32 * 4.8 + 0.8);
                            let y = bounds.bottom() - h;
                            window.paint_quad(
                                fill(Bounds::new(point(x, y), size(bw, h)), color)
                                    .corner_radii(px(1.3)),
                            );
                        }
                    }
                    AgentFact::Blocked => {
                        let blink = (t * 1.4) % 1.0;
                        let op = if blink < 0.1 || (blink > 0.2 && blink < 0.3) {
                            0.32
                        } else {
                            1.0
                        };
                        let h = px(9.0);
                        let y = bounds.top() + (bounds.size.height - h) * 0.5;
                        for dx in [3.0_f32, 8.2] {
                            window.paint_quad(
                                fill(
                                    Bounds::new(point(bounds.left() + px(dx), y), size(bw, h)),
                                    color.opacity(op),
                                )
                                .corner_radii(px(1.3)),
                            );
                        }
                    }
                    AgentFact::Error => {
                        // Classic '!' stem + dot
                        let cx_pos = bounds.left() + px(5.6);
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(cx_pos, bounds.top() + px(0.5)),
                                    size(px(2.8), px(6.8)),
                                ),
                                color,
                            )
                            .corner_radii(px(1.4)),
                        );
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(cx_pos, bounds.bottom() - px(3.0)),
                                    size(px(2.8), px(2.8)),
                                ),
                                color,
                            )
                            .corner_radii(px(1.4)),
                        );
                    }
                    AgentFact::Done => {
                        // Stepped ascending completion bars
                        for (i, h) in [4.0_f32, 7.0, 10.5].into_iter().enumerate() {
                            let x = bounds.left() + px(i as f32 * 4.8 + 0.8);
                            let y = bounds.bottom() - px(h);
                            window.paint_quad(
                                fill(Bounds::new(point(x, y), size(bw, px(h))), color)
                                    .corner_radii(px(1.3)),
                            );
                        }
                    }
                    AgentFact::Idle | AgentFact::Unknown => {
                        for i in 0..3 {
                            let x = bounds.left() + px(i as f32 * 4.8 + 0.8);
                            let y = bounds.bottom() - px(3.0);
                            window.paint_quad(
                                fill(
                                    Bounds::new(point(x, y), size(bw, px(3.0))),
                                    color.opacity(0.4),
                                )
                                .corner_radii(px(1.3)),
                            );
                        }
                    }
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_5x5_has_crisp_blocked_and_done_shapes() {
        let blocked = matrix_opacities(5, AgentFact::Blocked, 0.5);
        assert_eq!(blocked.len(), 25);
        assert_eq!(blocked.iter().filter(|&&o| o > 0.5).count(), 6);

        let done = matrix_opacities(5, AgentFact::Done, 0.0);
        assert_eq!(done.iter().filter(|&&o| o > 0.5).count(), 5);

        let lattice = matrix_opacities(3, AgentFact::Done, 0.0);
        assert_eq!(lattice.len(), 9);
        assert_eq!(lattice.iter().filter(|&&o| o > 0.5).count(), 4);
    }
}
