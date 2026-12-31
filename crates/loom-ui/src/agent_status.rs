//! Five selectable, pill-free, animated Agent status indicator styles with
//! smooth state-to-state transitions (gated by reduced motion / window focus).
use crate::{
    theme::{AgentStatusStyle, ThemeTokens},
    ui_tokens::ease_out_cubic,
};
use gpui::{
    AnyElement, Bounds, Div, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Point, Styled,
    Window, canvas, div, fill, point, px, rgb, size,
};
use loom_core::AgentFact;
use std::{f32::consts::TAU, time::Instant};

/// Normalized 0..=1 eased progress for sequential geometric icon draw-in phases.
pub(crate) fn draw_progress(elapsed_s: f32, start_s: f32, dur_s: f32) -> f32 {
    if dur_s <= 0.0 {
        return f32::from(elapsed_s >= start_s);
    }
    ease_out_cubic(((elapsed_s - start_s) / dur_s).clamp(0.0, 1.0))
}

pub fn fact_color(fact: AgentFact, theme: ThemeTokens) -> u32 {
    match fact {
        AgentFact::Working => theme.state_working,
        AgentFact::Blocked => theme.state_blocked,
        AgentFact::Error => theme.state_error,
        AgentFact::Done => theme.state_done,
        AgentFact::Idle | AgentFact::Unknown => theme.text_secondary,
    }
}

/// Renders a style icon directly from `(fact, state_since, continuous_started)`.
/// Used by both sidebar rows and the Settings live preview bar.
pub(crate) fn indicator_for_fact(
    style: AgentStatusStyle,
    fact: AgentFact,
    theme: ThemeTokens,
    animating: bool,
    state_since: Instant,
    continuous_started: Instant,
) -> AnyElement {
    let color: Hsla = rgb(fact_color(fact, theme)).into();
    match style {
        AgentStatusStyle::Glyphs => {
            glyphs(fact, color, animating, state_since, continuous_started).into_any_element()
        }
        AgentStatusStyle::Lattice => dot_matrix(
            3,
            12.0,
            1.5,
            fact,
            color,
            animating,
            (state_since, continuous_started),
        )
        .into_any_element(),
        AgentStatusStyle::Matrix => dot_matrix(
            5,
            16.0,
            0.9,
            fact,
            color,
            animating,
            (state_since, continuous_started),
        )
        .into_any_element(),
        AgentStatusStyle::PulseBars => {
            pulse_bars(fact, color, animating, state_since, continuous_started).into_any_element()
        }
        AgentStatusStyle::StatusRail => {
            status_rail_preview(fact, color, animating, state_since, continuous_started)
        }
    }
}

const ENTER: f32 = 0.30;
const EXIT: f32 = 0.14;

#[derive(Clone, Copy)]
pub(crate) struct Transition {
    current: AgentFact,
    since: Instant,
    previous: Option<(AgentFact, Instant)>,
}

impl Transition {
    pub fn new(fact: AgentFact) -> Self {
        Self {
            current: fact,
            since: Instant::now(),
            previous: None,
        }
    }

    pub fn set(&mut self, fact: AgentFact) {
        if fact != self.current {
            self.previous = Some((self.current, self.since));
            self.current = fact;
            self.since = Instant::now();
        }
    }

    pub fn render(
        &self,
        style: AgentStatusStyle,
        theme: ThemeTokens,
        animating: bool,
        started: Instant,
    ) -> Div {
        let rail = style == AgentStatusStyle::StatusRail;
        let mut slot = if rail {
            div()
                .absolute()
                .left(px(3.))
                .top(px(6.))
                .bottom(px(6.))
                .w(px(RAIL_WIDTH))
        } else {
            let width = match style {
                AgentStatusStyle::Lattice => 12.,
                AgentStatusStyle::Matrix => 16.,
                AgentStatusStyle::PulseBars => 14.,
                _ => 18.,
            };
            div().relative().flex_none().w(px(width)).h(px(18.))
        };
        let age = if animating {
            self.since.elapsed().as_secs_f32()
        } else {
            ENTER
        };
        let layer = |fact, since, alpha| {
            let icon = if rail {
                rail_paint(
                    fact,
                    rgb(fact_color(fact, theme)).into(),
                    animating,
                    started,
                )
                .into_any_element()
            } else {
                indicator_for_fact(style, fact, theme, animating, since, started)
            };
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(alpha)
                .child(icon)
        };
        if age < ENTER {
            slot = slot.child(
                canvas(
                    |_, _, _| (),
                    |_, _, window, _| window.request_animation_frame(),
                )
                .absolute()
                .inset_0(),
            );
        }
        if age < EXIT
            && let Some((outgoing, since)) = self.previous
        {
            slot = slot.child(layer(outgoing, since, 1. - fade(age, EXIT)));
        }
        slot.child(layer(self.current, self.since, fade(age, ENTER)))
    }
}

fn fade(age: f32, duration: f32) -> f32 {
    let p = (age / duration).clamp(0., 1.);
    p * p * (3. - 2. * p)
}

#[test]
fn transitions_do_not_restart_on_republication_and_exit_first() {
    let mut state = Transition::new(AgentFact::Working);
    let since = state.since;
    state.set(AgentFact::Working);
    assert_eq!(state.since, since);
    state.set(AgentFact::Done);
    assert_eq!(state.previous.unwrap().0, AgentFact::Working);
    assert_eq!(fade(EXIT, EXIT), 1.);
    assert!(fade(EXIT, ENTER) < 0.5);
    assert_eq!(fade(ENTER, ENTER), 1.);
}

fn working_segment(phase: f32) -> (f32, f32) {
    // Smooth turnaround at either end, with a longer highlight in motion.
    let wave = (phase * TAU).cos();
    let length = 0.34 + 0.17 * (1. - wave * wave);
    ((1. - length) * (1. - wave) * 0.5, length)
}

#[test]
fn working_highlight_stays_inside_and_wraps_smoothly() {
    for tick in 0..=100 {
        let (top, len) = working_segment(tick as f32 / 100.);
        assert!(top >= 0. && top + len <= 1.001);
    }
    assert!((working_segment(0.999).0 - working_segment(0.001).0).abs() < 0.001);
}

fn rail_paint(fact: AgentFact, color: Hsla, animating: bool, started: Instant) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let active = animating && !cx.reduce_motion();
            let t = started.elapsed().as_secs_f32();
            let radius = bounds.size.width * 0.5;
            if active && matches!(fact, AgentFact::Working | AgentFact::Blocked) {
                window.request_animation_frame();
            }
            match fact {
                AgentFact::Working => {
                    let (top, len) = working_segment(if active { (t % 2.1) / 2.1 } else { 0.25 });
                    window.paint_quad(fill(bounds, color.opacity(0.24)).corner_radii(radius));
                    let highlight = Bounds::new(
                        point(bounds.left(), bounds.top() + bounds.size.height * top),
                        size(bounds.size.width, bounds.size.height * len),
                    );
                    window.paint_quad(fill(highlight, color).corner_radii(radius));
                }
                AgentFact::Blocked if active => {
                    window.paint_quad(
                        fill(bounds, color.opacity(0.77 + 0.23 * (t * 4.2).cos()))
                            .corner_radii(radius),
                    );
                }
                AgentFact::Idle | AgentFact::Unknown => {}
                _ => window.paint_quad(fill(bounds, color).corner_radii(radius)),
            }
        },
    )
    .size_full()
}

const RAIL_WIDTH: f32 = 3.;

fn status_rail_preview(
    fact: AgentFact,
    color: Hsla,
    animating: bool,
    state_since: Instant,
    started: Instant,
) -> AnyElement {
    let mut rail = div().flex_none().w(px(RAIL_WIDTH)).h(px(18.));
    if animating && state_since.elapsed().as_secs_f32() < ENTER {
        rail = rail
            .opacity(fade(state_since.elapsed().as_secs_f32(), ENTER))
            .child(
                canvas(
                    |_, _, _| (),
                    |_, _, window, _| window.request_animation_frame(),
                )
                .absolute()
                .inset_0(),
            );
    }
    rail.child(rail_paint(fact, color, animating, started))
        .into_any_element()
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
    let steps = ((20.0 * sweep.abs() / TAU).ceil() as usize).max(2);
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

fn stroke_segment_progress(
    from: Point<Pixels>,
    to: Point<Pixels>,
    progress: f32,
    width: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.01 {
        return;
    }
    let end = point(from.x + (to.x - from.x) * p, from.y + (to.y - from.y) * p);
    stroke_line(from, end, width, color, window);
}

/// Default 18px bold rounded geometric line glyphs with stroke-draw entrance animations.
fn glyphs(
    fact: AgentFact,
    color: Hsla,
    animating: bool,
    state_since: Instant,
    started: Instant,
) -> Div {
    div().size(px(18.0)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let active = animating && !cx.reduce_motion();
                let age = state_since.elapsed().as_secs_f32();
                let c = bounds.center();
                let r = px(6.2);
                let w = px(2.0);
                match fact {
                    AgentFact::Working => {
                        let (angle, sweep) = if active {
                            window.request_animation_frame();
                            let enter = draw_progress(age, 0.0, 0.28);
                            (
                                (started.elapsed().as_secs_f32() % 1.05) / 1.05 * TAU,
                                TAU * (0.16 + 0.56 * enter),
                            )
                        } else {
                            (0.0, TAU * 0.72)
                        };
                        stroke_arc(c, r, angle, sweep, w, color, window);
                    }
                    AgentFact::Blocked => {
                        // Breathing open ring + rhythmic double-nudge arrow
                        stroke_arc(c, r, -TAU * 0.34, TAU * 0.68, px(1.9), color, window);
                        let dx = if active {
                            window.request_animation_frame();
                            let phase = started.elapsed().as_secs_f32() * 5.6;
                            px(phase.sin() * 1.7)
                        } else {
                            px(0.0)
                        };
                        let left = c + point(px(-6.0) + dx, px(0.0));
                        let tip = c + point(px(1.8) + dx, px(0.0));
                        stroke_line(left, tip, px(1.9), color, window);
                        stroke_line(tip, tip + point(px(-2.8), px(-2.6)), px(1.9), color, window);
                        stroke_line(tip, tip + point(px(-2.8), px(2.6)), px(1.9), color, window);
                    }
                    AgentFact::Done => {
                        let (ring_p, leg1_p, leg2_p, halo_alpha) = if active {
                            window.request_animation_frame();
                            (
                                draw_progress(age, 0.0, 0.26),
                                draw_progress(age, 0.16, 0.15),
                                draw_progress(age, 0.29, 0.16),
                                0.08 + 0.18 * (started.elapsed().as_secs_f32() * 2.8).sin().abs(),
                            )
                        } else {
                            (1.0, 1.0, 1.0, 0.14)
                        };
                        stroke_arc(
                            c,
                            px(7.8),
                            -TAU * 0.25,
                            TAU * ring_p,
                            px(1.5),
                            color.opacity(halo_alpha),
                            window,
                        );
                        stroke_arc(c, r, -TAU * 0.25, TAU * ring_p, px(1.9), color, window);
                        let p1 = c + point(px(-2.9), px(0.2));
                        let p2 = c + point(px(-0.8), px(2.4));
                        let p3 = c + point(px(3.2), px(-2.1));
                        stroke_segment_progress(p1, p2, leg1_p, px(1.95), color, window);
                        stroke_segment_progress(p2, p3, leg2_p, px(1.95), color, window);
                    }
                    AgentFact::Error => {
                        // Dashed ring + sequential X stroke draw with damped horizontal settle shake.
                        let (ring_p, s1_p, s2_p, shake_x) = if active {
                            if age < 0.42 {
                                window.request_animation_frame();
                            }
                            let decay = (1.0 - (age / 0.38).clamp(0.0, 1.0)).powi(2);
                            let shake = (age * 46.0).sin() * 1.6 * decay;
                            (
                                draw_progress(age, 0.0, 0.18),
                                draw_progress(age, 0.10, 0.14),
                                draw_progress(age, 0.19, 0.14),
                                px(shake),
                            )
                        } else {
                            (1.0, 1.0, 1.0, px(0.0))
                        };
                        let sc = c + point(shake_x, px(0.0));
                        let segs = (ring_p * 8.0).ceil() as usize;
                        for i in 0..segs.min(8) {
                            let start = i as f32 * (TAU / 8.0);
                            stroke_arc(sc, r, start, TAU / 15.0, px(1.8), color, window);
                        }
                        let d = px(2.4);
                        stroke_segment_progress(
                            sc + point(-d, -d),
                            sc + point(d, d),
                            s1_p,
                            px(1.95),
                            color,
                            window,
                        );
                        stroke_segment_progress(
                            sc + point(d, -d),
                            sc + point(-d, d),
                            s2_p,
                            px(1.95),
                            color,
                            window,
                        );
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
    (state_since, started): (Instant, Instant),
) -> Div {
    let dot_px = (total_px - gap_px * (n - 1) as f32) / n as f32;
    div().size(px(total_px)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let active = animating && !cx.reduce_motion();
                let age = state_since.elapsed().as_secs_f32();
                let t = if active && matches!(fact, AgentFact::Working | AgentFact::Blocked) {
                    window.request_animation_frame();
                    started.elapsed().as_secs_f32()
                } else {
                    if active && matches!(fact, AgentFact::Done | AgentFact::Error) && age < 0.42 {
                        window.request_animation_frame();
                    }
                    0.0
                };
                let ops = matrix_opacities(n, fact, t);
                let step = dot_px + gap_px;
                let mid = (n - 1) as f32 / 2.0;
                for r in 0..n {
                    for c in 0..n {
                        let mut op = ops[r * n + c];
                        if op <= 0.01 {
                            continue;
                        }
                        if active && fact == AgentFact::Done {
                            let delay = (r + c) as f32 * 0.045;
                            op *= draw_progress(age, delay, 0.16);
                        } else if active && fact == AgentFact::Error {
                            let dist = ((c as f32 - mid).powi(2) + (r as f32 - mid).powi(2)).sqrt();
                            op *= draw_progress(age, dist * 0.055, 0.16);
                        }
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

/// Original v1 Pulse Bars with staggered rise/drop entrance animations.
fn pulse_bars(
    fact: AgentFact,
    color: Hsla,
    animating: bool,
    state_since: Instant,
    started: Instant,
) -> Div {
    div().w(px(14.0)).h(px(12.0)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let active = animating && !cx.reduce_motion();
                let age = state_since.elapsed().as_secs_f32();
                let t = if active && matches!(fact, AgentFact::Working | AgentFact::Blocked) {
                    window.request_animation_frame();
                    started.elapsed().as_secs_f32()
                } else {
                    if active && matches!(fact, AgentFact::Done | AgentFact::Error) && age < 0.40 {
                        window.request_animation_frame();
                    }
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
                        // Classic '!' stem drop + dot pop
                        let stem_p = if active {
                            draw_progress(age, 0.0, 0.18)
                        } else {
                            1.0
                        };
                        let dot_p = if active {
                            draw_progress(age, 0.14, 0.14)
                        } else {
                            1.0
                        };
                        let cx_pos = bounds.left() + px(5.6);
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(cx_pos, bounds.top() + px(0.5)),
                                    size(px(2.8), px(6.8 * stem_p)),
                                ),
                                color,
                            )
                            .corner_radii(px(1.4)),
                        );
                        if dot_p > 0.01 {
                            window.paint_quad(
                                fill(
                                    Bounds::new(
                                        point(cx_pos, bounds.bottom() - px(3.0)),
                                        size(px(2.8), px(2.8)),
                                    ),
                                    color.opacity(dot_p),
                                )
                                .corner_radii(px(1.4)),
                            );
                        }
                    }
                    AgentFact::Done => {
                        // Stepped ascending completion bars rising in sequence.
                        for (i, h) in [4.0_f32, 7.0, 10.5].into_iter().enumerate() {
                            let p = if active {
                                draw_progress(age, i as f32 * 0.08, 0.20)
                            } else {
                                1.0
                            };
                            let bar_h = h * p;
                            let x = bounds.left() + px(i as f32 * 4.8 + 0.8);
                            let y = bounds.bottom() - px(bar_h);
                            window.paint_quad(
                                fill(Bounds::new(point(x, y), size(bw, px(bar_h))), color)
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

    #[test]
    fn draw_progress_clamps_and_orders_sequential_phases() {
        assert_eq!(draw_progress(0.0, 0.16, 0.15), 0.0);
        assert_eq!(draw_progress(1.0, 0.16, 0.15), 1.0);
        let mid = draw_progress(0.235, 0.16, 0.15);
        assert!(mid > 0.0 && mid < 1.0);
        assert!(draw_progress(0.20, 0.0, 0.26) > draw_progress(0.20, 0.16, 0.15));
    }
}
