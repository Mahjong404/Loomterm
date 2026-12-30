//! Desktop display preferences are independent of Provider policy. Every
//! policy click carries the exact revision whose value the user saw.
use crate::{
    WorkspaceView,
    theme::{AgentStatusStyle, Backdrop, CursorKind, PaneHeaderMode, StartDirMode, ThemeMode},
    ui_tokens::{
        POPOVER_MS, RADIUS_CARD, RADIUS_CTRL, TEXT_BASE, TEXT_MD, modal_scrim, popover_surface,
        spring_soft, unified_card,
    },
};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px, relative, rgb,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

mod updates;
pub(crate) use updates::Updates;

fn default_true() -> bool {
    true
}
fn default_ui_font_size() -> f32 {
    14.0
}
fn default_light_theme() -> String {
    "loom-light".into()
}
fn default_dark_theme() -> String {
    "loom-dark".into()
}
fn default_opacity() -> f32 {
    0.84
}
fn default_font_family() -> String {
    "JetBrainsMono Nerd Font Mono".into()
}
fn default_font_size() -> f32 {
    13.5
}
fn default_line_height() -> f32 {
    1.42
}
fn default_scrollback() -> u32 {
    10_000
}
fn default_fields() -> [bool; 5] {
    [true; 5]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub chinese: bool,
    pub reduced_motion: bool,
    pub single_line: bool,
    #[serde(default = "default_fields")]
    pub fields: [bool; 5],
    pub pinned: bool,
    pub automatic_updates: bool,
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default = "default_light_theme")]
    pub light_theme: String,
    #[serde(default = "default_dark_theme")]
    pub dark_theme: String,
    #[serde(default)]
    pub backdrop: Backdrop,
    #[serde(default = "default_true")]
    pub background_blur: bool,
    #[serde(default = "default_opacity")]
    pub background_opacity: f32,
    #[serde(default = "default_font_family")]
    pub font_family: String,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_ui_font_size")]
    pub ui_font_size: f32,
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    #[serde(default = "default_scrollback")]
    pub scrollback: u32,
    #[serde(default)]
    pub cursor_kind: CursorKind,
    #[serde(default)]
    pub pane_header_mode: PaneHeaderMode,
    #[serde(default)]
    pub show_status_bar: bool,
    #[serde(default = "default_true")]
    pub smart_ctrl_c: bool,
    #[serde(default)]
    pub copy_on_select: bool,
    #[serde(default)]
    pub right_click_quick_action: bool,
    #[serde(default)]
    pub start_dir_mode: StartDirMode,
    #[serde(default)]
    pub custom_start_dir: String,
    #[serde(default)]
    pub default_shell_id: String,
    #[serde(default)]
    pub agent_status_style: AgentStatusStyle,
    #[serde(default = "default_true")]
    pub show_branch_tag: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            chinese: true,
            reduced_motion: false,
            single_line: false,
            fields: [true; 5],
            pinned: false,
            automatic_updates: false,
            theme_mode: ThemeMode::System,
            light_theme: default_light_theme(),
            dark_theme: default_dark_theme(),
            backdrop: Backdrop::Acrylic,
            background_blur: true,
            background_opacity: default_opacity(),
            font_family: default_font_family(),
            font_size: default_font_size(),
            ui_font_size: default_ui_font_size(),
            line_height: default_line_height(),
            scrollback: default_scrollback(),
            cursor_kind: CursorKind::Bar,
            pane_header_mode: PaneHeaderMode::Auto,
            show_status_bar: false,
            smart_ctrl_c: true,
            copy_on_select: false,
            right_click_quick_action: false,
            start_dir_mode: StartDirMode::Home,
            custom_start_dir: String::new(),
            default_shell_id: String::new(),
            agent_status_style: AgentStatusStyle::Glyphs,
            show_branch_tag: true,
        }
    }
}

impl Preferences {
    pub fn effective_pane_header_mode(&self) -> PaneHeaderMode {
        if self.pinned && self.pane_header_mode == PaneHeaderMode::Auto {
            PaneHeaderMode::Always
        } else {
            self.pane_header_mode
        }
    }
}

impl WorkspaceView {
    pub(crate) fn sheet_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let colors = self.theme;
        let glass = self.glass();
        div()
            .id(id.into())
            .cursor_pointer()
            .rounded(px(RADIUS_CTRL))
            .border_1()
            .border_color(glass.border_subtle(colors))
            .px_2p5()
            .py_1()
            .text_size(px(TEXT_MD))
            .text_color(rgb(colors.accent_primary))
            .bg(glass.selected_fill(colors))
            .hover(move |d| d.bg(glass.hover_overlay(colors)))
            .child(label.into())
            .on_click(cx.listener(move |this, _, _, cx| {
                click(this, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }

    pub(crate) fn sheet(
        &self,
        id: &'static str,
        title: &'static str,
        close: AnyElement,
        body: Div,
    ) -> AnyElement {
        let glass = self.glass();
        let card = popover_surface(self.theme, glass)
            .flex()
            .flex_col()
            .w(relative(0.95))
            .max_w(px(610.))
            .max_h(relative(0.94))
            .rounded(px(RADIUS_CARD))
            .p_4()
            .gap_3()
            .text_size(px(TEXT_BASE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(TEXT_BASE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(close),
            )
            .child(div().id(id).min_h_0().overflow_y_scroll().child(body));
        let card = if self.animating {
            card.with_animation(
                format!("sheet-enter-{id}"),
                Animation::new(Duration::from_millis(POPOVER_MS)),
                |d, t| {
                    let s = spring_soft(t);
                    d.opacity(t.clamp(0.0, 1.0)).mt(px(8. * (1. - s)))
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_center()
            .bg(modal_scrim(0.42))
            .child(card)
            .into_any_element()
    }

    pub(crate) fn sheet_card(&self) -> Div {
        unified_card(self.theme, self.glass())
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_shrink_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_preferences_keep_automatic_release_checks_opt_in_and_default_new_fields() {
        let old: Preferences = serde_json::from_str(r#"{"chinese":true}"#).unwrap();
        assert!(old.chinese);
        assert!(!old.automatic_updates);
        assert_eq!(old.fields, [true; 5]);
        assert_eq!(old.theme_mode, ThemeMode::System);
        assert_eq!(old.light_theme, "loom-light");
        assert_eq!(old.dark_theme, "loom-dark");
        assert_eq!(old.backdrop, Backdrop::Acrylic);
        assert!(old.background_blur);
        assert!((old.background_opacity - 0.84).abs() < 0.001);
        assert!(!old.show_status_bar);
        assert!(old.smart_ctrl_c);
        assert_eq!(old.pane_header_mode, PaneHeaderMode::Auto);
        assert_eq!(old.start_dir_mode, StartDirMode::Home);
        assert_eq!(old.agent_status_style, AgentStatusStyle::Glyphs);
        assert!(old.show_branch_tag);
        assert!((old.ui_font_size - 14.0).abs() < 0.001);
        assert_eq!(old.scrollback, 10_000);
        assert!(Preferences::default().chinese);
    }

    #[test]
    fn legacy_pinned_and_floating_pill_normalize_consistently() {
        let mut p: Preferences =
            serde_json::from_str(r#"{"pinned":true,"pane_header_mode":"auto"}"#).unwrap();
        assert_eq!(p.effective_pane_header_mode(), PaneHeaderMode::Always);
        // Selecting Auto clears the legacy pinned override.
        p.pane_header_mode = PaneHeaderMode::Auto;
        p.pinned = false;
        assert_eq!(p.effective_pane_header_mode(), PaneHeaderMode::Auto);

        let pill: Preferences =
            serde_json::from_str(r#"{"pane_header_mode":"floating_pill"}"#).unwrap();
        assert_eq!(
            pill.effective_pane_header_mode(),
            PaneHeaderMode::FloatingPill
        );
    }
}
