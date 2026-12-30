//! Built-in Loom Neutral defaults, Ely palettes, and the 12 bundled Ghostty presets.
use super::ThemeTokens;
use ely_gpui_component::theme::Palette;
use gpui::Hsla;
use std::sync::LazyLock;

pub const DEFAULT_LIGHT_ID: &str = "loom-light";
pub const DEFAULT_DARK_ID: &str = "loom-dark";

#[derive(Clone, Debug, PartialEq)]
pub struct ThemePreset {
    pub id: &'static str,
    pub name: &'static str,
    pub zh_name: &'static str,
    pub tokens: ThemeTokens,
}

impl ThemePreset {
    pub fn display_name(&self, chinese: bool) -> &'static str {
        if chinese { self.zh_name } else { self.name }
    }
}

const GHOSTTY_FILES: [(&str, &str, &str, &str); 12] = [
    (
        "catppuccin-mocha",
        "Catppuccin Mocha",
        "摩卡（Mocha）",
        include_str!("../../../../assets/themes/catppuccin-mocha"),
    ),
    (
        "catppuccin-macchiato",
        "Catppuccin Macchiato",
        "玛奇朵（Macchiato）",
        include_str!("../../../../assets/themes/catppuccin-macchiato"),
    ),
    (
        "catppuccin-frappe",
        "Catppuccin Frappé",
        "冰咖（Frappé）",
        include_str!("../../../../assets/themes/catppuccin-frappe"),
    ),
    (
        "catppuccin-latte",
        "Catppuccin Latte",
        "拿铁（Latte）",
        include_str!("../../../../assets/themes/catppuccin-latte"),
    ),
    (
        "tokyo-night",
        "Tokyo Night",
        "东京夜色",
        include_str!("../../../../assets/themes/tokyo-night"),
    ),
    (
        "dracula",
        "Dracula",
        "德古拉（Dracula）",
        include_str!("../../../../assets/themes/dracula"),
    ),
    (
        "nord",
        "Nord",
        "北欧霜蓝（Nord）",
        include_str!("../../../../assets/themes/nord"),
    ),
    (
        "gruvbox-dark",
        "Gruvbox Dark",
        "复古暖棕（Gruvbox）",
        include_str!("../../../../assets/themes/gruvbox-dark"),
    ),
    (
        "rose-pine",
        "Rosé Pine",
        "玫瑰松影（Rosé Pine）",
        include_str!("../../../../assets/themes/rose-pine"),
    ),
    (
        "solarized-light",
        "Solarized Light",
        "日光琥珀（Solarized）",
        include_str!("../../../../assets/themes/solarized-light"),
    ),
    (
        "one-light",
        "One Light",
        "素白（One Light）",
        include_str!("../../../../assets/themes/one-light"),
    ),
    (
        "kanagawa-wave",
        "Kanagawa Wave",
        "神奈川浪（Kanagawa）",
        include_str!("../../../../assets/themes/kanagawa-wave"),
    ),
];

static PRESETS: LazyLock<Vec<ThemePreset>> = LazyLock::new(|| {
    let mut list = vec![
        ThemePreset {
            id: DEFAULT_DARK_ID,
            name: "Loom Neutral Dark",
            zh_name: "Loom 中性深",
            tokens: ThemeTokens::dark(),
        },
        ThemePreset {
            id: DEFAULT_LIGHT_ID,
            name: "Loom Neutral Light",
            zh_name: "Loom 中性浅",
            tokens: ThemeTokens::light(),
        },
        ely_preset(
            "ely-dark",
            "Ely Dark",
            "Ely 深色",
            Palette::dark(false),
            true,
        ),
        ely_preset(
            "ely-light",
            "Ely Light",
            "Ely 浅色",
            Palette::light(false),
            false,
        ),
    ];
    for (id, name, zh_name, text) in GHOSTTY_FILES {
        if let Some(tokens) = parse_ghostty(text) {
            list.push(ThemePreset {
                id,
                name,
                zh_name,
                tokens,
            });
        }
    }
    list
});

pub fn all_presets() -> &'static [ThemePreset] {
    &PRESETS
}

pub fn find_preset(id: &str) -> Option<&'static ThemePreset> {
    all_presets().iter().find(|p| p.id == id)
}

fn hsla_to_u32(color: Hsla) -> u32 {
    let r = color.to_rgb();
    let byte = |v: f32| ((v.clamp(0.0, 1.0) * 255.0).round()) as u32;
    (byte(r.r) << 16) | (byte(r.g) << 8) | byte(r.b)
}

fn mix_u32(a: u32, b: u32, ratio: f32) -> u32 {
    let t = ratio.clamp(0.0, 1.0);
    let lerp = |shift: u32| {
        let ca = ((a >> shift) & 0xff) as f32;
        let cb = ((b >> shift) & 0xff) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u32
    };
    (lerp(16) << 16) | (lerp(8) << 8) | lerp(0)
}

fn luminance(c: u32) -> f32 {
    let ch = |shift: u32| ((c >> shift) & 0xff) as f32 / 255.0;
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

fn ely_preset(
    id: &'static str,
    name: &'static str,
    zh_name: &'static str,
    p: Palette,
    is_dark: bool,
) -> ThemePreset {
    let bg = hsla_to_u32(p.bg);
    let fg = hsla_to_u32(p.fg);
    let accent = hsla_to_u32(p.focus);
    let ansi = p.ansi.map(hsla_to_u32);
    ThemePreset {
        id,
        name,
        zh_name,
        tokens: ThemeTokens {
            is_dark,
            bg_window: mix_u32(bg, 0x000000, if is_dark { 0.25 } else { 0.06 }),
            bg_surface: hsla_to_u32(p.surface),
            bg_terminal: bg,
            border_subtle: hsla_to_u32(p.border),
            border_active: hsla_to_u32(p.border_strong),
            hover_bg: hsla_to_u32(p.hover),
            text_primary: fg,
            text_secondary: hsla_to_u32(p.fg_muted),
            accent_primary: accent,
            accent_selected: mix_u32(bg, accent, 0.20),
            state_working: ansi[4],
            state_blocked: ansi[3],
            state_done: ansi[2],
            state_error: ansi[1],
            cursor: accent,
            selection_bg: hsla_to_u32(p.selection),
            ansi,
        },
    }
}

fn parse_hex(s: &str) -> Option<u32> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn parse_ghostty(text: &str) -> Option<ThemeTokens> {
    let mut ansi = [None::<u32>; 16];
    let mut bg = None;
    let mut fg = None;
    let mut cursor = None;
    let mut selection = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (key, val) = (k.trim(), v.trim());
        match key {
            "palette" => {
                let Some((idx, color)) = val.split_once('=') else {
                    continue;
                };
                if let Ok(i) = idx.trim().parse::<usize>()
                    && i < 16
                {
                    ansi[i] = parse_hex(color);
                }
            }
            "background" => bg = parse_hex(val),
            "foreground" => fg = parse_hex(val),
            "cursor-color" => cursor = parse_hex(val),
            "selection-background" => selection = parse_hex(val),
            _ => {}
        }
    }
    let bg_term = bg?;
    let text_primary = fg?;
    let mut colors = [0u32; 16];
    for (i, slot) in ansi.into_iter().enumerate() {
        colors[i] = slot?;
    }
    let is_dark = luminance(bg_term) < 0.5;
    let accent = colors[4];
    let bg_window = if is_dark {
        mix_u32(bg_term, 0x000000, 0.22)
    } else {
        mix_u32(bg_term, text_primary, 0.08)
    };
    let bg_surface = if is_dark {
        mix_u32(bg_term, text_primary, 0.03)
    } else {
        mix_u32(bg_term, 0xFFFFFF, 0.35)
    };
    Some(ThemeTokens {
        is_dark,
        bg_window,
        bg_surface,
        bg_terminal: bg_term,
        border_subtle: mix_u32(bg_term, text_primary, 0.12),
        border_active: mix_u32(bg_term, accent, 0.36),
        hover_bg: mix_u32(bg_term, text_primary, 0.08),
        text_primary,
        // Match ELYTerminal's 0.80 contrast mix so secondary text stays crisp on light & dark.
        text_secondary: mix_u32(bg_term, text_primary, 0.80),
        accent_primary: accent,
        accent_selected: mix_u32(bg_term, accent, 0.18),
        state_working: colors[4],
        state_blocked: colors[3],
        state_done: colors[2],
        state_error: colors[1],
        cursor: cursor.unwrap_or(accent),
        selection_bg: selection.unwrap_or_else(|| mix_u32(bg_term, accent, 0.35)),
        ansi: colors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_twelve_ghostty_presets_parse_cleanly() {
        let presets = all_presets();
        assert_eq!(presets.len(), 16);
        assert!(find_preset("catppuccin-mocha").unwrap().tokens.is_dark);
        assert!(!find_preset("one-light").unwrap().tokens.is_dark);
        assert!(!find_preset("catppuccin-latte").unwrap().tokens.is_dark);
        for preset in presets {
            assert!(!preset.zh_name.trim().is_empty());
        }
        assert!(find_preset("loom-dark").unwrap().zh_name.contains("Loom"));
        assert!(find_preset("loom-light").unwrap().zh_name.contains("Loom"));
    }
}
