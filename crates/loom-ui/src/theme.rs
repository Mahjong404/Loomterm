//! Semantic tokens, theme presets, linked layered glass derivation, and Ely palette sync.
mod presets;

pub use presets::{ThemePreset, all_presets, find_preset};

use ely_gpui_component::theme::{Mix, Mode, Palette, Syntax, Theme};
use gpui::{App, Hsla, Rgba, WindowBackgroundAppearance, rgb, rgba};
use serde::{Deserialize, Serialize};

/// Background backdrop material on platforms that support system blur.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    #[default]
    Acrylic,
    Mica,
    MicaAlt,
}

/// Five selectable animated Agent status indicator styles (pill-free).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatusStyle {
    /// Default 18px bold rounded geometric line glyphs.
    #[default]
    Glyphs,
    /// 3x3 (9-dot) matrix pulses inspired by ELYTerminal.
    Lattice,
    /// 5x5 (25-dot) matrix pulses with sharp ?, check, and cross shapes.
    Matrix,
    /// Original 3-bar dynamic equalizer / stepped completion bars.
    PulseBars,
    /// 3.5px left flowing status rail + tinted timestamp (zero icon width).
    StatusRail,
}
/// Appearance selection mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Terminal cursor shape preference.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorKind {
    #[default]
    Bar,
    Block,
    Underline,
}

/// Pane header visibility policy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneHeaderMode {
    #[default]
    Auto,
    Always,
    FloatingPill,
    Off,
}

/// Default working directory strategy for newly created Tabs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartDirMode {
    #[default]
    Home,
    ActiveCwd,
    Custom,
}

/// Semantic colors resolved for the active theme preset and appearance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThemeTokens {
    pub is_dark: bool,
    pub bg_window: u32,
    pub bg_surface: u32,
    pub bg_terminal: u32,
    pub border_subtle: u32,
    pub border_active: u32,
    pub hover_bg: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub accent_primary: u32,
    pub accent_selected: u32,
    pub state_working: u32,
    pub state_blocked: u32,
    pub state_done: u32,
    pub state_error: u32,
    pub cursor: u32,
    pub selection_bg: u32,
    pub ansi: [u32; 16],
}

impl ThemeTokens {
    /// Restrained neutral light default with high-contrast calibrated status tokens.
    pub const fn light() -> Self {
        Self {
            is_dark: false,
            bg_window: 0xE8ECF2,
            bg_surface: 0xF6F7FA,
            bg_terminal: 0xFCFDFF,
            border_subtle: 0xDDE1E8,
            border_active: 0xB7C4DC,
            hover_bg: 0xECEFF5,
            text_primary: 0x1F232C,
            text_secondary: 0x64748B,
            accent_primary: 0x2563EB,
            accent_selected: 0xE3ECFB,
            state_working: 0x1D4ED8,
            state_blocked: 0xD97706,
            state_done: 0x059669,
            state_error: 0xDC2626,
            cursor: 0x2563EB,
            selection_bg: 0xC6D8FA,
            ansi: [
                0x24292F, 0xDC2626, 0x059669, 0xD97706, 0x1D4ED8, 0x7C3AED, 0x0E7490, 0x64748B,
                0x475569, 0xEF4444, 0x10B981, 0xF59E0B, 0x2563EB, 0x8B5CF6, 0x06B6D4, 0x94A3B8,
            ],
        }
    }

    /// Restrained neutral dark default matching the v0.2.1 Winc-inspired spec.
    pub const fn dark() -> Self {
        Self {
            is_dark: true,
            bg_window: 0x141518,
            bg_surface: 0x1B1C20,
            bg_terminal: 0x16171B,
            border_subtle: 0x2A2C33,
            border_active: 0x444A58,
            hover_bg: 0x23252C,
            text_primary: 0xE6E7EB,
            text_secondary: 0x9499A6,
            accent_primary: 0x6E9BF2,
            accent_selected: 0x252E40,
            state_working: 0x60A5FA,
            state_blocked: 0xF59E0B,
            state_done: 0x34D399,
            state_error: 0xF87171,
            cursor: 0x6E9BF2,
            selection_bg: 0x3B5B8F,
            ansi: [
                0x1B1D23, 0xE06C75, 0x7EC699, 0xE5C07B, 0x6E9BF2, 0xC678DD, 0x56B6C2, 0xC8CCD4,
                0x5C6370, 0xF87171, 0x98DCA8, 0xFBBF24, 0x88B2FA, 0xD898EB, 0x74CBD6, 0xECEEF2,
            ],
        }
    }

    pub fn from_preset(preset: &ThemePreset) -> Self {
        preset.tokens
    }
}

/// Progressive surface alphas derived from one user opacity slider (`0.40..=1.0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayeredGlass {
    pub opaque: bool,
    pub window_alpha: f32,
    pub rail_alpha: f32,
    pub terminal_alpha: f32,
}

impl LayeredGlass {
    /// Computes linked layered alphas with a readability floor for light themes
    /// so bright surfaces never wash out over dark desktop wallpapers.
    pub fn from_opacity_for(opacity: f32, is_dark: bool) -> Self {
        let clamped = opacity.clamp(0.40, 1.0);
        if clamped >= 0.995 {
            return Self {
                opaque: true,
                window_alpha: 1.0,
                rail_alpha: 1.0,
                terminal_alpha: 1.0,
            };
        }
        if is_dark {
            Self {
                opaque: false,
                window_alpha: (clamped - 0.14).max(0.28),
                rail_alpha: (clamped - 0.05).max(0.38),
                terminal_alpha: (clamped + 0.06).min(0.97),
            }
        } else {
            // Light mode keeps strong white-surface backing for crisp dark text.
            let t = (clamped - 0.40) / 0.60;
            Self {
                opaque: false,
                window_alpha: 0.72 + 0.28 * t,
                rail_alpha: 0.82 + 0.18 * t,
                terminal_alpha: 0.88 + 0.12 * t,
            }
        }
    }

    /// Computes linked layered alphas assuming dark mode defaults.
    #[cfg(test)]
    pub fn from_opacity(opacity: f32) -> Self {
        Self::from_opacity_for(opacity, true)
    }

    pub fn bg_window(self, tokens: ThemeTokens) -> Rgba {
        with_alpha(tokens.bg_window, self.window_alpha)
    }

    pub fn bg_rail(self, tokens: ThemeTokens) -> Rgba {
        with_alpha(tokens.bg_surface, self.rail_alpha)
    }

    pub fn bg_terminal(self, tokens: ThemeTokens) -> Rgba {
        with_alpha(tokens.bg_terminal, self.terminal_alpha)
    }

    /// High-density opaque-tinted popover surface (GPUI 0.3 has no per-element
    /// backdrop blur, so popovers over text must stay 97% solid to stay legible).
    pub fn bg_popover(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            rgb(tokens.bg_surface)
        } else if tokens.is_dark {
            with_alpha(0x1E2027, 0.97)
        } else {
            with_alpha(0xFAFBFD, 0.98)
        }
    }

    /// Soft translucent card fill inside Settings / modals / About.
    pub fn card_bg(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            rgb(tokens.bg_surface)
        } else if tokens.is_dark {
            rgba(0xFFFFFF0D)
        } else {
            rgba(0xFFFFFFB8)
        }
    }

    /// Floating-capsule active item background (Option C).
    pub fn floating_card_bg(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            if tokens.is_dark {
                rgb(0x282B34)
            } else {
                rgb(0xFFFFFF)
            }
        } else if tokens.is_dark {
            rgba(0xFFFFFF17)
        } else {
            rgba(0xFFFFFFD9)
        }
    }

    /// Floating-capsule active item highlight border (Option C).
    pub fn floating_card_border(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            rgb(tokens.border_active)
        } else if tokens.is_dark {
            rgba(0xFFFFFF2A)
        } else {
            rgba(0x181C2624)
        }
    }

    pub fn border_subtle(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            rgb(tokens.border_subtle)
        } else if tokens.is_dark {
            rgba(0xFFFFFF18)
        } else {
            rgba(0x181C261A)
        }
    }

    pub fn border_strong(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            rgb(tokens.border_active)
        } else if tokens.is_dark {
            rgba(0xFFFFFF29)
        } else {
            rgba(0x181C262E)
        }
    }

    pub fn hover_overlay(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            rgb(tokens.hover_bg)
        } else if tokens.is_dark {
            rgba(0xFFFFFF12)
        } else {
            rgba(0x181C260E)
        }
    }

    pub fn selected_fill(self, tokens: ThemeTokens) -> Rgba {
        if self.opaque {
            rgb(tokens.accent_selected)
        } else {
            with_alpha(
                tokens.accent_primary,
                if tokens.is_dark { 0.18 } else { 0.14 },
            )
        }
    }
}

pub fn with_alpha(color: u32, alpha: f32) -> Rgba {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgba((color << 8) | a)
}

/// Resolves the GPUI OS window background appearance for the given opacity, blur, and backdrop.
pub fn resolve_window_background(
    opacity: f32,
    blur: bool,
    backdrop: Backdrop,
    supports_mica: bool,
) -> WindowBackgroundAppearance {
    if opacity >= 0.995 {
        return WindowBackgroundAppearance::Opaque;
    }
    if !blur {
        return WindowBackgroundAppearance::Transparent;
    }
    match backdrop {
        Backdrop::Mica if supports_mica => WindowBackgroundAppearance::MicaBackdrop,
        Backdrop::MicaAlt if supports_mica => WindowBackgroundAppearance::MicaAltBackdrop,
        _ => WindowBackgroundAppearance::Blurred,
    }
}

/// Resolves the active `ThemeTokens` from preferences and OS dark appearance.
pub fn resolve_tokens(
    mode: ThemeMode,
    light_id: &str,
    dark_id: &str,
    system_dark: bool,
) -> ThemeTokens {
    let use_dark = match mode {
        ThemeMode::System => system_dark,
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    };
    let chosen_id = if use_dark { dark_id } else { light_id };
    find_preset(chosen_id)
        .map(ThemeTokens::from_preset)
        .unwrap_or_else(|| {
            if use_dark {
                ThemeTokens::dark()
            } else {
                ThemeTokens::light()
            }
        })
}

/// Keeps `ely_gpui_component`'s built-in messages (e.g. `Browse...` / `浏览...`)
/// synchronized with Loomterm's language setting.
pub fn sync_ely_locale(chinese: bool, cx: &mut App) {
    use ely_gpui_component::i18n::I18n;
    let tag = if chinese { "zh-CN" } else { "en-US" };
    if !cx.has_global::<I18n>() {
        cx.set_global(I18n::new(tag).catalog("zh-CN", &[]).catalog("en-US", &[]));
    } else if cx.global::<I18n>().locale().tag != tag {
        I18n::set_locale(tag, cx);
    }
}

/// Pushes resolved tokens and glass alpha into `ely_gpui_component`'s global Theme.
pub fn sync_ely_theme(tokens: ThemeTokens, glass: LayeredGlass, cx: &mut App) {
    let mode = if tokens.is_dark {
        Mode::Dark
    } else {
        Mode::Light
    };
    let base = if tokens.is_dark {
        Palette::dark(false)
    } else {
        Palette::light(false)
    };
    let hsla = |v: u32| -> Hsla { rgb(v).into() };
    let bg = hsla(tokens.bg_surface);
    let fg = hsla(tokens.text_primary);
    let accent = hsla(tokens.accent_primary);
    let tint = |s: f32| bg.mix(&fg, s);
    let wash = |c: Hsla| bg.mix(&c, 0.16);
    let ansi = tokens.ansi.map(hsla);
    // Elevate `surface` above translucent glass cards and recess `sunken` tracks
    // so SegmentedControl thumbs and Slider knobs never suffer figure-ground inversion.
    let (sunken, surface, border, border_strong, tooltip_bg) = if tokens.is_dark {
        (
            bg.mix(&hsla(0x000000), 0.42),
            bg.mix(&fg, 0.12),
            tint(0.13),
            tint(0.24),
            bg.mix(&fg, 0.12)
                .alpha(if glass.opaque { 1.0 } else { 0.94 }),
        )
    } else {
        (
            bg.mix(&fg, 0.08),
            hsla(0xFFFFFF),
            tint(0.13),
            tint(0.26),
            hsla(0xFFFFFF).alpha(if glass.opaque { 1.0 } else { 0.96 }),
        )
    };
    let palette = Palette {
        bg,
        surface,
        sunken,
        overlay: tint(0.06),
        hover: tint(0.08),
        active: tint(0.14),
        border,
        border_strong,
        fg,
        fg_muted: hsla(tokens.text_secondary),
        fg_subtle: tint(0.55),
        fg_disabled: tint(0.36),
        accent,
        accent_hover: accent.mix(&fg, 0.12),
        on_accent: if tokens.is_dark {
            hsla(0x101318)
        } else {
            hsla(0xFFFFFF)
        },
        focus: accent,
        link: accent,
        selection: hsla(tokens.selection_bg).alpha(0.62),
        success: hsla(tokens.state_done),
        warning: hsla(tokens.state_blocked),
        danger: hsla(tokens.state_error),
        info: hsla(tokens.state_working),
        success_subtle: wash(hsla(tokens.state_done)),
        warning_subtle: wash(hsla(tokens.state_blocked)),
        danger_subtle: wash(hsla(tokens.state_error)),
        info_subtle: wash(hsla(tokens.state_working)),
        glass: bg.alpha(glass.rail_alpha),
        tooltip_bg,
        tooltip_fg: fg,
        chart: [
            ansi[4], ansi[6], ansi[3], ansi[5], ansi[2], ansi[1], ansi[12], ansi[14],
        ],
        ansi,
        syntax: Syntax {
            keyword: ansi[5],
            string: ansi[2],
            number: ansi[3],
            comment: tint(0.55),
            function: ansi[4],
            type_name: ansi[6],
            constant: ansi[3],
            property: ansi[1],
            tag: ansi[1],
            attribute: ansi[3],
            operator: tint(0.8),
            punctuation: tint(0.8),
            variable: fg,
        },
        ..base
    };
    Theme::set_palette(mode, Some(palette), cx);
    Theme::set_mode_now(mode, cx);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MotionTokens {
    pub fast_ms: u16,
    pub normal_ms: u16,
    pub long_ms: u16,
}

impl MotionTokens {
    pub const STANDARD: Self = Self {
        fast_ms: 100,
        normal_ms: 160,
        long_ms: 220,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layered_glass_degrades_to_opaque_at_100_percent() {
        let opaque = LayeredGlass::from_opacity(1.0);
        assert!(opaque.opaque);
        assert_eq!(opaque.window_alpha, 1.0);
        assert_eq!(opaque.rail_alpha, 1.0);
        assert_eq!(opaque.terminal_alpha, 1.0);

        let glass = LayeredGlass::from_opacity(0.84);
        assert!(!glass.opaque);
        assert!(glass.window_alpha < glass.rail_alpha);
        assert!(glass.rail_alpha < glass.terminal_alpha);
        assert!(glass.terminal_alpha <= 0.97);

        let light = LayeredGlass::from_opacity_for(0.50, false);
        assert!(light.window_alpha >= 0.72);
        assert!(light.rail_alpha >= 0.82);
        assert!(light.terminal_alpha >= 0.88);
    }

    #[test]
    fn window_background_respects_mica_availability() {
        assert_eq!(
            resolve_window_background(1.0, true, Backdrop::Acrylic, true),
            WindowBackgroundAppearance::Opaque
        );
        assert_eq!(
            resolve_window_background(0.8, false, Backdrop::Mica, true),
            WindowBackgroundAppearance::Transparent
        );
        assert_eq!(
            resolve_window_background(0.8, true, Backdrop::Mica, true),
            WindowBackgroundAppearance::MicaBackdrop
        );
        assert_eq!(
            resolve_window_background(0.8, true, Backdrop::MicaAlt, true),
            WindowBackgroundAppearance::MicaAltBackdrop
        );
        assert_eq!(
            resolve_window_background(0.8, true, Backdrop::Mica, false),
            WindowBackgroundAppearance::Blurred
        );
    }

    #[test]
    fn preset_lookup_and_resolution_fall_back_safely() {
        assert!(all_presets().len() >= 16);
        assert_eq!(
            resolve_tokens(ThemeMode::Dark, "loom-light", "nonexistent", false),
            ThemeTokens::dark()
        );
        assert_eq!(
            resolve_tokens(ThemeMode::Light, "nonexistent", "loom-dark", true),
            ThemeTokens::light()
        );
    }
}
