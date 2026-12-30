//! Unified Design Tokens (12/8/6px radii, 11/12/13px type scale), frosted
//! overlay builders, floating capsule active state, and interruptible spring
//! motion helpers.
use crate::theme::{LayeredGlass, ThemeTokens};
use ely_gpui_component::{
    primitives::{Icon, IconName},
    theme::IconSize,
};
use gpui::{
    Div, ElementId, Hsla, InteractiveElement, ParentElement, Stateful, Styled, div,
    prelude::FluentBuilder, px, rgb, rgba,
};
use std::time::{Duration, Instant};

// Three-level corner radius scale.
pub const RADIUS_CARD: f32 = 12.0;
pub const RADIUS_CTRL: f32 = 8.0;
pub const RADIUS_BADGE: f32 = 6.0;

// Three-level interface typography scale.
pub const TEXT_SM: f32 = 11.0;
pub const TEXT_MD: f32 = 12.0;
pub const TEXT_BASE: f32 = 13.0;

// Spring-damped motion personality (Option B: 180–240ms subtle overshoot).
pub const POPOVER_MS: u64 = 180;
pub const RAIL_MS: u64 = 220;
pub const STATUS_BAR_MS: u64 = 240;
pub const STATUS_SWAP_MS: u64 = 180;

/// Fast settle curve without bounce (good for opacity & layout fade).
pub fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// Smooth accelerate/decelerate curve for bottom status bar slide transitions.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

/// Smooth spring-damped curve with a subtle ~4% overshoot (Option B).
pub fn spring_soft(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let c1 = 1.15;
    let c3 = c1 + 1.0;
    1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
}

/// Interruptible 0..=1 slide state for collapsible rails and overlays.
/// Reversing mid-flight starts seamlessly from the current interpolated share.
#[derive(Clone, Copy, Debug)]
pub struct AnimatedToggle {
    target: bool,
    from: f32,
    since: Instant,
    duration: Duration,
    ease_in_out: bool,
}

impl AnimatedToggle {
    pub fn new(open: bool, duration_ms: u64) -> Self {
        Self {
            target: open,
            from: f32::from(open),
            since: Instant::now() - Duration::from_millis(duration_ms),
            duration: Duration::from_millis(duration_ms),
            ease_in_out: false,
        }
    }

    pub fn with_ease_in_out(mut self) -> Self {
        self.ease_in_out = true;
        self
    }

    fn curve(&self, t: f32) -> f32 {
        if self.ease_in_out {
            ease_in_out_cubic(t)
        } else {
            ease_out_cubic(t)
        }
    }

    pub fn set(&mut self, open: bool, animated: bool) {
        if self.target == open {
            return;
        }
        let current = if animated {
            self.raw_progress()
        } else {
            f32::from(open)
        };
        self.target = open;
        self.from = current;
        self.since = if animated {
            Instant::now()
        } else {
            Instant::now() - self.duration
        };
    }

    fn raw_progress(&self) -> f32 {
        let t = (self.since.elapsed().as_secs_f32() / self.duration.as_secs_f32().max(0.001))
            .clamp(0.0, 1.0);
        let goal = f32::from(self.target);
        self.from + (goal - self.from) * self.curve(t)
    }

    /// Returns `(interpolated_progress_0_to_1, still_animating)`.
    pub fn sample(&self, animated: bool) -> (f32, bool) {
        if !animated {
            return (f32::from(self.target), false);
        }
        let t = self.since.elapsed().as_secs_f32() / self.duration.as_secs_f32().max(0.001);
        if t >= 1.0 {
            (f32::from(self.target), false)
        } else {
            let goal = f32::from(self.target);
            let p = (self.from + (goal - self.from) * self.curve(t)).clamp(0.0, 1.0);
            (p, true)
        }
    }
}

/// Unified 88% frosted-glass popover surface for menus, dropdowns, find bar,
/// modals, confirm dialogs, and resize pills.
pub fn popover_surface(theme: ThemeTokens, glass: LayeredGlass) -> Div {
    div()
        .rounded(px(RADIUS_CTRL))
        .border_1()
        .border_color(glass.border_strong(theme))
        .bg(glass.bg_popover(theme))
        .text_color(rgb(theme.text_primary))
        .text_size(px(TEXT_MD))
        .shadow_lg()
}

/// Unified 12px glass card shared by Settings, About, Updates, Links, and modals.
pub fn unified_card(theme: ThemeTokens, glass: LayeredGlass) -> Div {
    div()
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(glass.border_subtle(theme))
        .bg(glass.card_bg(theme))
        .text_color(rgb(theme.text_primary))
}

/// Unified floating-capsule active styling (Option C) for sidebar Tabs & Settings nav.
pub fn apply_floating_capsule(
    el: Div,
    theme: ThemeTokens,
    glass: LayeredGlass,
    active: bool,
) -> Div {
    el.rounded(px(RADIUS_CTRL))
        .border_1()
        .border_color(if active {
            glass.floating_card_border(theme)
        } else {
            Hsla::transparent_black().into()
        })
        .when(active, |d| d.bg(glass.floating_card_bg(theme)).shadow_sm())
}

/// Unified modal scrim (soft translucent dark veil).
pub fn modal_scrim(alpha: f32) -> gpui::Rgba {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgba((0x080A12 << 8) | a)
}

/// Clamps a context menu position inside the visible viewport with 8px margin.
pub fn clamp_popup_pos(
    x: f32,
    y: f32,
    menu_w: f32,
    menu_h: f32,
    vp_w: f32,
    vp_h: f32,
) -> (f32, f32) {
    let max_x = (vp_w - menu_w - 8.0).max(8.0);
    let max_y = (vp_h - menu_h - 8.0).max(8.0);
    let rx = if x + menu_w > vp_w - 8.0 && x >= menu_w {
        x - menu_w
    } else {
        x
    };
    let ry = if y + menu_h > vp_h - 8.0 && y >= menu_h {
        y - menu_h
    } else {
        y
    };
    (rx.clamp(8.0, max_x), ry.clamp(8.0, max_y))
}

#[cfg(test)]
mod popup_tests {
    use super::*;

    #[test]
    fn clamp_popup_pos_keeps_tall_menu_inside_min_viewport() {
        let vp_w = 420.0_f32;
        let vp_h = 320.0_f32;
        let max_h = (vp_h - 16.0).max(120.0);
        let est_h = 340.0_f32.min(max_h);
        let (x, y) = clamp_popup_pos(415.0, 315.0, 224.0, est_h, vp_w, vp_h);
        assert!(x >= 8.0 && x + 224.0 <= vp_w - 8.0);
        assert!(y >= 8.0 && y + est_h <= vp_h - 8.0);
    }
}

/// Unified context-menu row: icon + label + optional right-aligned monospace
/// shortcut hint + soft-red hover for destructive actions.
pub fn menu_item(
    id: impl Into<ElementId>,
    theme: ThemeTokens,
    glass: LayeredGlass,
    icon: IconName,
    label: &'static str,
    shortcut: Option<&'static str>,
    danger: bool,
) -> Stateful<Div> {
    let danger_hover = if theme.is_dark {
        rgba(0xF8717129)
    } else {
        rgba(0xDC26261E)
    };
    let fg = if danger {
        theme.state_error
    } else {
        theme.text_primary
    };
    let ic = if danger {
        theme.state_error
    } else {
        theme.text_secondary
    };
    div()
        .id(id)
        .px_2p5()
        .py_1p5()
        .rounded(px(RADIUS_BADGE))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .text_size(px(TEXT_MD))
        .text_color(rgb(fg))
        .hover(move |s| {
            s.bg(if danger {
                danger_hover
            } else {
                glass.hover_overlay(theme)
            })
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).size(IconSize::Xs).color(rgb(ic)))
                .child(label),
        )
        .when_some(shortcut, |d, hint| {
            d.child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.text_secondary))
                    .child(hint),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_settle_at_endpoints_and_spring_has_subtle_overshoot() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_in_out_cubic(0.0), 0.0);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-5);
        assert_eq!(ease_in_out_cubic(1.0), 1.0);
        assert_eq!(spring_soft(0.0), 0.0);
        assert_eq!(spring_soft(1.0), 1.0);
        assert!(spring_soft(0.75) > 1.0);
    }

    #[test]
    fn ease_in_out_toggle_reverses_smoothly() {
        let mut toggle = AnimatedToggle::new(false, STATUS_BAR_MS).with_ease_in_out();
        assert_eq!(toggle.sample(true).0, 0.0);
        toggle.set(true, true);
        let (mid, running) = toggle.sample(true);
        assert!(running && (0.0..=1.0).contains(&mid));
        toggle.set(false, true);
        let (rev, rev_running) = toggle.sample(true);
        assert!(rev_running && (0.0..=1.0).contains(&rev));
    }

    #[test]
    fn animated_toggle_reverses_without_jumping() {
        let mut toggle = AnimatedToggle::new(false, 200);
        assert_eq!(toggle.sample(true).0, 0.0);
        toggle.set(true, false);
        assert_eq!(toggle.sample(true).0, 1.0);
        toggle.set(false, true);
        let (p, running) = toggle.sample(true);
        assert!(running && p > 0.0 && p <= 1.0);
    }
}
