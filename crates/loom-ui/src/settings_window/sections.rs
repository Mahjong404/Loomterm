//! Settings sections using unified 12px glass cards, 11/12/13px typography,
//! and Ely's spring-animated `SegmentedControl` slider indicators.
use super::{
    SettingsWindow,
    domain_slider::{DomainSliderConfig, domain_slider},
    number_unit_input::{NumberUnitConfig, number_unit_input},
};
use crate::{
    Command,
    i18n::Key,
    shortcuts::cheatsheet,
    theme::{
        AgentStatusStyle, Backdrop, CursorKind, LayeredGlass, PaneHeaderMode, StartDirMode,
        ThemeMode, ThemePreset, ThemeTokens, all_presets,
    },
    ui_tokens::{RADIUS_BADGE, RADIUS_CTRL, TEXT_BASE, TEXT_MD, TEXT_SM, unified_card},
};
use ely_gpui_component::{
    buttons::SegmentedControl,
    forms::{PathInput, Switch},
    theme::ControlSize,
};
use gpui::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder, px, rgb, rgba,
};
use loom_core::ProviderMode;
use loom_protocol::Action;

fn section_card(theme: ThemeTokens, glass: LayeredGlass, title: &'static str) -> Div {
    unified_card(theme, glass)
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .text_size(px(TEXT_BASE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title),
        )
}

fn page_title(title: &'static str) -> Div {
    div()
        .text_size(px(15.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(title)
}

fn setting_line(
    theme: ThemeTokens,
    label: &'static str,
    desc: Option<&'static str>,
    control: impl gpui::IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .flex_1()
                .child(div().text_size(px(TEXT_MD)).child(label))
                .when_some(desc, |d, text| {
                    d.child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.text_secondary))
                            .child(text),
                    )
                }),
        )
        .child(control)
}

fn theme_group_grid(
    presets: Vec<&'static ThemePreset>,
    chinese: bool,
    theme: ThemeTokens,
    glass: LayeredGlass,
    active_dark_id: &str,
    active_light_id: &str,
    ws: gpui::Entity<crate::WorkspaceView>,
) -> Div {
    let mut rows = div().flex().flex_col().gap_2();
    for chunk in presets.chunks(3) {
        let mut row = div().flex().w_full().gap_2();
        for preset in chunk {
            let id = preset.id;
            let is_dark = preset.tokens.is_dark;
            let is_paired = if is_dark {
                active_dark_id == id
            } else {
                active_light_id == id
            };
            let is_active = is_paired && is_dark == theme.is_dark;
            let is_opposite_default = is_paired && is_dark != theme.is_dark;
            let badge_text = if is_active {
                Some((crate::i18n::translate(chinese, Key::ThemeActive), true))
            } else if is_opposite_default {
                Some((
                    crate::i18n::translate(
                        chinese,
                        if is_dark {
                            Key::ThemePairedDark
                        } else {
                            Key::ThemePairedLight
                        },
                    ),
                    false,
                ))
            } else {
                None
            };
            let ws_click = ws.clone();
            let preview_border = if is_dark {
                rgba(0xFFFFFF18)
            } else {
                rgba(0x00000024)
            };
            let bar_fg = if is_dark { 0xE6E7EB } else { 0x1F232C };
            row = row.child(
                div()
                    .id(format!("theme-pick-{id}"))
                    .flex_1()
                    .min_w_0()
                    .p_2()
                    .rounded(px(RADIUS_CTRL + 2.0))
                    .border_1()
                    .when(is_opposite_default, |d| d.border_dashed())
                    .border_color(if is_active {
                        rgb(theme.accent_primary)
                    } else if is_opposite_default {
                        glass.border_strong(theme)
                    } else {
                        glass.border_subtle(theme)
                    })
                    .bg(if is_active {
                        glass.selected_fill(theme)
                    } else {
                        glass.bg_window(theme)
                    })
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .hover(move |s| s.bg(glass.hover_overlay(theme)))
                    // Mini multi-color terminal preview card.
                    .child(
                        div()
                            .w_full()
                            .h(px(28.))
                            .px(px(6.))
                            .py(px(5.))
                            .rounded(px(RADIUS_BADGE))
                            .border_1()
                            .border_color(preview_border)
                            .bg(rgb(preset.tokens.bg_terminal))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .size(px(5.))
                                            .rounded_full()
                                            .bg(rgb(preset.tokens.ansi[1])),
                                    )
                                    .child(
                                        div()
                                            .size(px(5.))
                                            .rounded_full()
                                            .bg(rgb(preset.tokens.ansi[3])),
                                    )
                                    .child(
                                        div()
                                            .size(px(5.))
                                            .rounded_full()
                                            .bg(rgb(preset.tokens.ansi[2])),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .w(px(34.))
                                            .h(px(3.))
                                            .rounded_full()
                                            .bg(rgb(preset.tokens.accent_primary)),
                                    )
                                    .child(
                                        div()
                                            .w(px(20.))
                                            .h(px(3.))
                                            .rounded_full()
                                            .bg(rgb(bar_fg))
                                            .opacity(0.4),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(theme.text_primary))
                                    .child(preset.display_name(chinese)),
                            )
                            .when_some(badge_text, |d, (label, active_badge)| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px_1()
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .text_size(px(9.5))
                                        .bg(if active_badge {
                                            glass.selected_fill(theme)
                                        } else {
                                            glass.hover_overlay(theme)
                                        })
                                        .text_color(rgb(if active_badge {
                                            theme.accent_primary
                                        } else {
                                            theme.text_secondary
                                        }))
                                        .child(label),
                                )
                            }),
                    )
                    .on_click(move |_, _, cx| {
                        ws_click.update(cx, |v, cx| {
                            if is_dark {
                                v.prefs.dark_theme = id.into();
                                if v.prefs.theme_mode == ThemeMode::Light {
                                    v.prefs.theme_mode = ThemeMode::Dark;
                                }
                            } else {
                                v.prefs.light_theme = id.into();
                                if v.prefs.theme_mode == ThemeMode::Dark {
                                    v.prefs.theme_mode = ThemeMode::Light;
                                }
                            }
                            cx.notify();
                        });
                    }),
            );
        }
        // Keep trailing rows aligned to the 3-column grid.
        for _ in chunk.len()..3 {
            row = row.child(div().flex_1().min_w_0());
        }
        rows = rows.child(row);
    }
    rows
}

impl SettingsWindow {
    pub(super) fn appearance_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.workspace.read(cx).prefs.clone();
        let supports_mica = self.workspace.read(cx).env.supports_mica;
        let ws = self.workspace.clone();

        let selected_bd = match prefs.backdrop {
            Backdrop::Acrylic => "acrylic",
            Backdrop::Mica if supports_mica => "mica",
            Backdrop::MicaAlt if supports_mica => "mica_alt",
            _ => "acrylic",
        };
        let mut bd_seg = SegmentedControl::new("seg-backdrop", selected_bd)
            .size(ControlSize::Sm)
            .segment("acrylic", self.tr(cx, Key::BackdropAcrylic), None);
        if supports_mica {
            bd_seg = bd_seg
                .segment("mica", self.tr(cx, Key::BackdropMica), None)
                .segment("mica_alt", self.tr(cx, Key::BackdropMicaAlt), None);
        }
        let ws_bd = ws.clone();
        let bd_seg = bd_seg.on_change(move |val, _, cx| {
            let next = match val.as_ref() {
                "mica" => Backdrop::Mica,
                "mica_alt" => Backdrop::MicaAlt,
                _ => Backdrop::Acrylic,
            };
            ws_bd.update(cx, |v, cx| {
                v.prefs.backdrop = next;
                cx.notify();
            });
        });

        let pct = (prefs.background_opacity * 100.0).round();
        let ws_op = ws.clone();
        let op_slider = domain_slider(
            DomainSliderConfig {
                id: "win-opacity",
                visual_min: 0.0,
                visual_max: 100.0,
                domain_min: 40.0,
                domain_max: 100.0,
                step: 1.0,
                value: pct,
                readout: format!("{pct:.0}%"),
                limit_notice: Some(self.tr(cx, Key::MinOpacityReached)),
            },
            theme,
            move |val, _, cx| {
                ws_op.update(cx, |v, cx| {
                    v.prefs.background_opacity = (val / 100.0).clamp(0.40, 1.0);
                    cx.notify();
                });
            },
            window,
            cx,
        );

        let ws_blur = ws.clone();
        let ws_reduce = ws.clone();
        let ws_mode = ws.clone();
        let mode_val = match prefs.theme_mode {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        };
        let mode_seg = SegmentedControl::new("seg-theme-mode", mode_val)
            .size(ControlSize::Sm)
            .segment("system", self.tr(cx, Key::FollowSystem), None)
            .segment("light", self.tr(cx, Key::LightMode), None)
            .segment("dark", self.tr(cx, Key::DarkMode), None)
            .on_change(move |val, _, cx| {
                let next = match val.as_ref() {
                    "light" => ThemeMode::Light,
                    "dark" => ThemeMode::Dark,
                    _ => ThemeMode::System,
                };
                ws_mode.update(cx, |v, cx| {
                    v.prefs.theme_mode = next;
                    cx.notify();
                });
            });

        let material_card = section_card(theme, glass, self.tr(cx, Key::WindowMaterial))
            .child(setting_line(
                theme,
                self.tr(cx, Key::BackgroundMaterial),
                Some(self.tr(cx, Key::WindowMaterialDesc)),
                bd_seg,
            ))
            .child(setting_line(
                theme,
                self.tr(cx, Key::BackgroundBlur),
                Some(self.tr(cx, Key::BackgroundBlurDesc)),
                Switch::new("bg-blur", prefs.background_blur).on_change(move |on, _, cx| {
                    ws_blur.update(cx, |v, cx| {
                        v.prefs.background_blur = on;
                        cx.notify();
                    });
                }),
            ))
            .child(setting_line(
                theme,
                self.tr(cx, Key::BackgroundOpacity),
                Some(self.tr(cx, Key::BackgroundOpacityDesc)),
                op_slider,
            ))
            .child(setting_line(
                theme,
                self.tr(cx, Key::ThemeModeLabel),
                None,
                mode_seg,
            ))
            .child(setting_line(
                theme,
                self.tr(cx, Key::ReduceMotion),
                None,
                Switch::new("reduce-motion", prefs.reduced_motion).on_change(move |on, _, cx| {
                    ws_reduce.update(cx, |v, cx| {
                        v.prefs.reduced_motion = on;
                        cx.notify();
                    });
                }),
            ));

        let dark_presets: Vec<_> = all_presets().iter().filter(|p| p.tokens.is_dark).collect();
        let light_presets: Vec<_> = all_presets().iter().filter(|p| !p.tokens.is_dark).collect();
        let themes_card = section_card(theme, glass, self.tr(cx, Key::Themes))
            .child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.text_secondary))
                    .child(self.tr(cx, Key::DarkTheme)),
            )
            .child(theme_group_grid(
                dark_presets,
                prefs.chinese,
                theme,
                glass,
                &prefs.dark_theme,
                &prefs.light_theme,
                ws.clone(),
            ))
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(theme)))
            .child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.text_secondary))
                    .child(self.tr(cx, Key::LightTheme)),
            )
            .child(theme_group_grid(
                light_presets,
                prefs.chinese,
                theme,
                glass,
                &prefs.dark_theme,
                &prefs.light_theme,
                ws,
            ));

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(page_title(self.tr(cx, Key::AppearanceAndMaterial)))
            .child(material_card)
            .child(themes_card)
    }

    pub(super) fn terminal_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (prefs, shells) = {
            let ws = self.workspace.read(cx);
            (ws.prefs.clone(), ws.env.shells.clone())
        };
        let ws = self.workspace.clone();

        let mut shell_grp = div().flex().flex_wrap().gap_1p5();
        for (idx, shell) in shells.into_iter().enumerate() {
            let id = shell.id.clone();
            let active = if prefs.default_shell_id.is_empty() {
                idx == 0
            } else {
                prefs.default_shell_id == shell.id
            };
            let ws = ws.clone();
            shell_grp = shell_grp.child(
                div()
                    .id(format!("def-shell-{id}"))
                    .cursor_pointer()
                    .px_2p5()
                    .py_1()
                    .rounded(px(RADIUS_CTRL))
                    .border_1()
                    .border_color(if active {
                        rgb(theme.accent_primary)
                    } else {
                        glass.border_subtle(theme)
                    })
                    .bg(if active {
                        glass.selected_fill(theme)
                    } else {
                        glass.bg_window(theme)
                    })
                    .text_size(px(TEXT_MD))
                    .text_color(rgb(if active {
                        theme.accent_primary
                    } else {
                        theme.text_primary
                    }))
                    .child(shell.name)
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        ws.update(cx, |v, cx| {
                            v.prefs.default_shell_id = id.clone();
                            cx.notify();
                        });
                    }),
            );
        }

        let ws_sd = ws.clone();
        let start_val = match prefs.start_dir_mode {
            StartDirMode::Home => "home",
            StartDirMode::ActiveCwd => "active",
            StartDirMode::Custom => "custom",
        };
        let start_seg = SegmentedControl::new("seg-start-dir", start_val)
            .size(ControlSize::Sm)
            .segment("home", self.tr(cx, Key::HomeFolder), None)
            .segment("active", self.tr(cx, Key::ActiveFolder), None)
            .segment("custom", self.tr(cx, Key::CustomFolder), None)
            .on_change(move |val, _, cx| {
                let next = match val.as_ref() {
                    "active" => StartDirMode::ActiveCwd,
                    "custom" => StartDirMode::Custom,
                    _ => StartDirMode::Home,
                };
                ws_sd.update(cx, |v, cx| {
                    v.prefs.start_dir_mode = next;
                    cx.notify();
                });
            });

        let custom_dir_row = (prefs.start_dir_mode == StartDirMode::Custom).then(|| {
            let input_state = self.custom_dir_input.clone();
            let ws_path = ws.clone();
            // Use the cached validation result updated on input change (no per-frame disk I/O).
            let notice = match self.custom_dir_state {
                super::CustomDirCheck::Empty => Some(self.tr(cx, Key::CustomFolderEmpty)),
                super::CustomDirCheck::Invalid => Some(self.tr(cx, Key::CustomFolderInvalid)),
                super::CustomDirCheck::Valid => None,
            };
            div()
                .pt_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    PathInput::new("custom-start-dir", &self.custom_dir_input)
                        .directories()
                        .on_choose(move |chosen, _, cx| {
                            let text = chosen.display().to_string();
                            input_state.update(cx, |ti, cx| ti.set_text(text.clone(), cx));
                            ws_path.update(cx, |v, cx| {
                                v.prefs.custom_start_dir = text;
                                cx.notify();
                            });
                        }),
                )
                .when_some(notice, |d, msg| {
                    d.child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.state_blocked))
                            .child(msg),
                    )
                })
        });

        let ws_fs = ws.clone();
        let ws_lh = ws.clone();
        let ws_ui = ws.clone();
        let ws_sb = ws.clone();
        let scrollback_ctrl = number_unit_input(
            NumberUnitConfig {
                id: "term-scrollback",
                value: f64::from(prefs.scrollback),
                min: 0.0,
                max: 100_000.0,
                step: 1_000.0,
                precision: 0,
                unit: if prefs.chinese { "行" } else { "ln" },
            },
            theme,
            move |val, _, cx| {
                ws_sb.update(cx, |v, cx| {
                    v.prefs.scrollback = val.round().clamp(0.0, 100_000.0) as u32;
                    cx.notify();
                });
            },
            window,
            cx,
        );
        let fs_ctrl = number_unit_input(
            NumberUnitConfig {
                id: "term-font-size",
                value: f64::from(prefs.font_size),
                min: 10.0,
                max: 22.0,
                step: 0.5,
                precision: 1,
                unit: "px",
            },
            theme,
            move |val, _, cx| {
                ws_fs.update(cx, |v, cx| {
                    v.prefs.font_size = (val as f32).clamp(10.0, 22.0);
                    cx.notify();
                });
            },
            window,
            cx,
        );
        let lh_ctrl = number_unit_input(
            NumberUnitConfig {
                id: "term-line-height",
                value: f64::from(prefs.line_height),
                min: 1.15,
                max: 1.85,
                step: 0.05,
                precision: 2,
                unit: "×",
            },
            theme,
            move |val, _, cx| {
                ws_lh.update(cx, |v, cx| {
                    v.prefs.line_height = (val as f32).clamp(1.15, 1.85);
                    cx.notify();
                });
            },
            window,
            cx,
        );
        let ui_ctrl = number_unit_input(
            NumberUnitConfig {
                id: "ui-font-size",
                value: f64::from(prefs.ui_font_size),
                min: 12.0,
                max: 16.0,
                step: 1.0,
                precision: 0,
                unit: "px",
            },
            theme,
            move |val, _, cx| {
                ws_ui.update(cx, |v, cx| {
                    v.prefs.ui_font_size = (val as f32).clamp(12.0, 16.0);
                    cx.notify();
                });
            },
            window,
            cx,
        );

        let reduced = prefs.reduced_motion || cx.reduce_motion() || !window.is_window_active();
        let (focused_on, pasting_on) = if reduced {
            (true, true)
        } else {
            let elapsed_ms = self.workspace.read(cx).started.elapsed().as_millis();
            window.request_animation_frame();
            (
                (elapsed_ms / 530).is_multiple_of(2),
                (elapsed_ms / 320).is_multiple_of(2),
            )
        };
        let preview_cursor = |color: u32, filled: bool, visible: bool, bar_w: f32| {
            // Unfocused state matches `paint.rs`: hollow rectangular outline across all shapes.
            if !filled {
                return div()
                    .w(px((prefs.font_size * 0.6).max(6.0)))
                    .h(px(prefs.font_size * 1.15))
                    .border_1()
                    .border_color(crate::theme::with_alpha(color, 0.42));
            }
            let inner = match prefs.cursor_kind {
                CursorKind::Bar => div()
                    .w(px(bar_w))
                    .h(px(prefs.font_size * 1.15))
                    .bg(rgb(color)),
                CursorKind::Block => div()
                    .w(px((prefs.font_size * 0.6).max(7.0)))
                    .h(px(prefs.font_size * 1.15))
                    .bg(rgb(color))
                    .opacity(0.78),
                CursorKind::Underline => div()
                    .w(px((prefs.font_size * 0.65).max(8.0)))
                    .h(px(2.5))
                    .mt(px(prefs.font_size * 0.9))
                    .bg(rgb(color)),
            };
            inner.opacity(if visible { 1.0 } else { 0.0 })
        };
        let preview_box = div()
            .p_3()
            .rounded(px(RADIUS_CTRL))
            .border_1()
            .border_color(glass.border_subtle(theme))
            .bg(rgb(theme.bg_terminal))
            .flex()
            .flex_col()
            .gap_1p5()
            .text_size(px(prefs.font_size))
            .line_height(px(prefs.font_size * prefs.line_height))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.state_done))
                            .child(format!("{}: ", self.tr(cx, Key::FocusedState))),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.text_primary))
                            .child("cargo check"),
                    )
                    .child(preview_cursor(theme.cursor, true, focused_on, 2.0)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.text_secondary))
                            .child(format!("{}: ", self.tr(cx, Key::UnfocusedState))),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.text_secondary))
                            .child("cargo check"),
                    )
                    .child(preview_cursor(theme.cursor, false, true, 2.0)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.state_blocked))
                            .child(format!("{}: ", self.tr(cx, Key::PastingState))),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.text_primary))
                            .child("paste buffer"),
                    )
                    .child(preview_cursor(theme.state_blocked, true, pasting_on, 3.0)),
            );

        let ws_cur = ws.clone();
        let cur_val = match prefs.cursor_kind {
            CursorKind::Bar => "bar",
            CursorKind::Block => "block",
            CursorKind::Underline => "underline",
        };
        let cur_seg = SegmentedControl::new("seg-cursor", cur_val)
            .size(ControlSize::Sm)
            .segment("bar", self.tr(cx, Key::CursorBar), None)
            .segment("block", self.tr(cx, Key::CursorBlock), None)
            .segment("underline", self.tr(cx, Key::CursorUnderline), None)
            .on_change(move |val, _, cx| {
                let next = match val.as_ref() {
                    "block" => CursorKind::Block,
                    "underline" => CursorKind::Underline,
                    _ => CursorKind::Bar,
                };
                ws_cur.update(cx, |v, cx| {
                    v.prefs.cursor_kind = next;
                    cx.notify();
                });
            });

        let ws_smart = ws.clone();
        let ws_cos = ws.clone();
        let ws_rc = ws.clone();

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(page_title(self.tr(cx, Key::TerminalAndShell)))
            .child(
                section_card(theme, glass, self.tr(cx, Key::DefaultShell))
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.text_secondary))
                            .child(self.tr(cx, Key::DefaultShellDesc)),
                    )
                    .child(shell_grp)
                    .child(div().h(px(1.)).bg(glass.border_subtle(theme)))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::StartDirectory),
                        Some(self.tr(cx, Key::StartDirectoryDesc)),
                        start_seg,
                    ))
                    .children(custom_dir_row),
            )
            .child(
                section_card(theme, glass, self.tr(cx, Key::TypographyAndCursor))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::UiFontSize),
                        None,
                        ui_ctrl,
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::FontSize),
                        None,
                        fs_ctrl,
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::LineHeight),
                        None,
                        lh_ctrl,
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::ScrollbackLines),
                        Some(self.tr(cx, Key::ScrollbackLinesDesc)),
                        scrollback_ctrl,
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::CursorStyle),
                        None,
                        cur_seg,
                    ))
                    .child(preview_box),
            )
            .child(
                section_card(theme, glass, self.tr(cx, Key::MouseAndClipboard))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::SmartCtrlC),
                        Some(self.tr(cx, Key::SmartCtrlCDesc)),
                        Switch::new("smart-ctrl-c", prefs.smart_ctrl_c).on_change(
                            move |on, _, cx| {
                                ws_smart.update(cx, |v, cx| {
                                    v.prefs.smart_ctrl_c = on;
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::CopyOnSelect),
                        Some(self.tr(cx, Key::CopyOnSelectDesc)),
                        Switch::new("copy-on-select", prefs.copy_on_select).on_change(
                            move |on, _, cx| {
                                ws_cos.update(cx, |v, cx| {
                                    v.prefs.copy_on_select = on;
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::RightClickQuick),
                        Some(self.tr(cx, Key::RightClickQuickDesc)),
                        Switch::new("rc-quick", prefs.right_click_quick_action).on_change(
                            move |on, _, cx| {
                                ws_rc.update(cx, |v, cx| {
                                    v.prefs.right_click_quick_action = on;
                                    cx.notify();
                                });
                            },
                        ),
                    )),
            )
    }

    pub(super) fn layout_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.workspace.read(cx).prefs.clone();
        let ws = self.workspace.clone();

        let ws_hdr = ws.clone();
        // Reflect effective mode (so legacy `pinned=true + Auto` displays as `Show` consistently).
        let hdr_val = match prefs.effective_pane_header_mode() {
            PaneHeaderMode::Auto => "auto",
            PaneHeaderMode::Always | PaneHeaderMode::FloatingPill => "always",
            PaneHeaderMode::Off => "off",
        };
        let hdr_seg = SegmentedControl::new("seg-pane-header", hdr_val)
            .size(ControlSize::Sm)
            .segment("auto", self.tr(cx, Key::Auto), None)
            .segment("always", self.tr(cx, Key::Show), None)
            .segment("off", self.tr(cx, Key::Off), None)
            .on_change(move |val, _, cx| {
                let next = match val.as_ref() {
                    "always" => PaneHeaderMode::Always,
                    "off" => PaneHeaderMode::Off,
                    _ => PaneHeaderMode::Auto,
                };
                ws_hdr.update(cx, |v, cx| {
                    v.prefs.pane_header_mode = next;
                    if next != PaneHeaderMode::Always {
                        v.prefs.pinned = false;
                    }
                    cx.notify();
                });
            });

        let ws_style = ws.clone();
        let style_val = match prefs.agent_status_style {
            AgentStatusStyle::Glyphs => "glyphs",
            AgentStatusStyle::Lattice => "lattice",
            AgentStatusStyle::Matrix => "matrix",
            AgentStatusStyle::PulseBars => "pulse_bars",
            AgentStatusStyle::StatusRail => "status_rail",
        };
        let style_seg = SegmentedControl::new("seg-agent-style", style_val)
            .size(ControlSize::Sm)
            .segment("glyphs", self.tr(cx, Key::StyleGlyphs), None)
            .segment("lattice", self.tr(cx, Key::StyleLattice), None)
            .segment("matrix", self.tr(cx, Key::StyleMatrix), None)
            .segment("pulse_bars", self.tr(cx, Key::StylePulseBars), None)
            .segment("status_rail", self.tr(cx, Key::StyleStatusRail), None)
            .on_change(cx.listener(move |this, val: &gpui::SharedString, _, cx| {
                let next = match val.as_ref() {
                    "lattice" => AgentStatusStyle::Lattice,
                    "matrix" => AgentStatusStyle::Matrix,
                    "pulse_bars" => AgentStatusStyle::PulseBars,
                    "status_rail" => AgentStatusStyle::StatusRail,
                    _ => AgentStatusStyle::Glyphs,
                };
                this.agent_preview_since = std::time::Instant::now();
                ws_style.update(cx, |v, cx| {
                    v.prefs.agent_status_style = next;
                    cx.notify();
                });
                cx.refresh_windows();
            }));

        let ws_lang = ws.clone();
        let lang_seg = SegmentedControl::new("seg-lang", if prefs.chinese { "zh" } else { "en" })
            .size(ControlSize::Sm)
            .segment("en", "English", None)
            .segment("zh", "简体中文", None)
            .on_change(move |val, _, cx| {
                let zh = val.as_ref() == "zh";
                ws_lang.update(cx, |v, cx| {
                    v.prefs.chinese = zh;
                    cx.notify();
                });
            });

        let ws_sb = ws.clone();
        let ws_single = ws.clone();
        let ws_branch = ws.clone();

        let mut fields = section_card(theme, glass, self.tr(cx, Key::TabTitles));
        for (idx, key) in [
            Key::AgentIcons,
            Key::TabTitles,
            Key::WorkingDirectories,
            Key::AgentStatus,
            Key::UnreadIndicators,
        ]
        .into_iter()
        .enumerate()
        {
            let ws = ws.clone();
            fields = fields.child(setting_line(
                theme,
                self.tr(cx, key),
                None,
                Switch::new(format!("sb-field-{idx}"), prefs.fields[idx]).on_change(
                    move |on, _, cx| {
                        ws.update(cx, |v, cx| {
                            v.prefs.fields[idx] = on;
                            cx.notify();
                        });
                    },
                ),
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(page_title(self.tr(cx, Key::LayoutAndInteraction)))
            .child(
                section_card(theme, glass, self.tr(cx, Key::AgentStatus))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_MD))
                                            .child(self.tr(cx, Key::StatusStyleLabel)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(TEXT_SM))
                                            .text_color(rgb(theme.text_secondary))
                                            .child(self.tr(cx, Key::StatusStyleDesc)),
                                    ),
                            )
                            .child(style_seg)
                            .child({
                                let (animating, started) = {
                                    let ws_r = ws.read(cx);
                                    (ws_r.animating || !prefs.reduced_motion, ws_r.started)
                                };
                                let preview_since = self.agent_preview_since;
                                let style = prefs.agent_status_style;
                                div()
                                    .rounded(px(RADIUS_CTRL))
                                    .border_1()
                                    .border_color(glass.border_subtle(theme))
                                    .bg(glass.bg_window(theme))
                                    .px_3()
                                    .py_2()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div().flex().items_center().gap_4().children(
                                            [
                                                (loom_core::AgentFact::Working, Key::Working),
                                                (loom_core::AgentFact::Blocked, Key::BlockedLabel),
                                                (loom_core::AgentFact::Done, Key::UnreadDone),
                                                (loom_core::AgentFact::Error, Key::Error),
                                            ]
                                            .into_iter()
                                            .map(
                                                |(fact, label_key)| {
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            crate::agent_status::indicator_for_fact(
                                                                style,
                                                                fact,
                                                                theme,
                                                                animating,
                                                                preview_since,
                                                                started,
                                                            ),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(TEXT_SM))
                                                                .text_color(rgb(
                                                                    theme.text_secondary
                                                                ))
                                                                .child(self.tr(cx, label_key)),
                                                        )
                                                },
                                            ),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .id("agent-preview-replay")
                                            .cursor_pointer()
                                            .size(px(24.))
                                            .rounded(px(RADIUS_BADGE))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(move |s| s.bg(glass.hover_overlay(theme)))
                                            .child(
                                                ely_gpui_component::primitives::Icon::new(
                                                    ely_gpui_component::primitives::IconName::RotateCcw,
                                                )
                                                .size(ely_gpui_component::theme::IconSize::Xs)
                                                .color(rgb(theme.text_secondary)),
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.agent_preview_since =
                                                    std::time::Instant::now();
                                                cx.notify();
                                            })),
                                    )
                            }),
                    )
                    .child(div().h(px(1.)).bg(glass.border_subtle(theme)))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::ShowBranchTag),
                        Some(self.tr(cx, Key::ShowBranchTagDesc)),
                        Switch::new("show-branch-tag", prefs.show_branch_tag).on_change(
                            move |on, _, cx| {
                                ws_branch.update(cx, |v, cx| {
                                    v.prefs.show_branch_tag = on;
                                    cx.notify();
                                });
                            },
                        ),
                    )),
            )
            .child(
                section_card(theme, glass, self.tr(cx, Key::LayoutAndInteraction))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::Language),
                        None,
                        lang_seg,
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::PaneHeaderModeLabel),
                        Some(self.tr(cx, Key::PaneHeaderModeDesc)),
                        hdr_seg,
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::ShowStatusBar),
                        Some(self.tr(cx, Key::ShowStatusBarDesc)),
                        Switch::new("show-status-bar", prefs.show_status_bar).on_change(
                            move |on, _, cx| {
                                ws_sb.update(cx, |v, cx| {
                                    v.prefs.show_status_bar = on;
                                    v.show_status = on;
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(setting_line(
                        theme,
                        self.tr(cx, Key::SingleLineSidebar),
                        None,
                        Switch::new("single-line-sb", prefs.single_line).on_change(
                            move |on, _, cx| {
                                ws_single.update(cx, |v, cx| {
                                    v.prefs.single_line = on;
                                    cx.notify();
                                });
                            },
                        ),
                    )),
            )
            .child(fields)
    }

    pub(super) fn shortcuts_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
        cx: &mut Context<Self>,
    ) -> Div {
        let chinese = self.workspace.read(cx).prefs.chinese;
        let mut card = section_card(theme, glass, self.tr(cx, Key::ReadOnlyCheatsheet));
        for (name, keys) in cheatsheet(chinese) {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py_1()
                    .border_b_1()
                    .border_color(glass.border_subtle(theme))
                    .child(div().text_size(px(TEXT_MD)).child(name))
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded(px(RADIUS_BADGE))
                            .bg(glass.bg_window(theme))
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.text_secondary))
                            .child(keys),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(page_title(self.tr(cx, Key::Shortcuts)))
            .child(card)
    }

    pub(super) fn provider_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
        cx: &mut Context<Self>,
    ) -> Div {
        let (policy, rev, policy_error, pending_mode, status, control_rows) = {
            let ws = self.workspace.read(cx);
            let rows: Vec<(String, String, crate::shell::panes::ControlOwner)> = ws
                .data
                .metadata
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, entry)| {
                    let label = crate::workspace::format_lock_label(k, entry);
                    let summary = crate::shell::panes::resolve_control_summary(
                        k,
                        entry,
                        &ws.data.access,
                        &ws.data.agents,
                    );
                    (k.clone(), label, summary.owner)
                })
                .collect();
            (
                ws.data.policy.clone(),
                ws.data.policy_rev,
                ws.data.policy_error.clone(),
                !ws.data.status["pending_mode"].is_null(),
                ws.data.status.clone(),
                rows,
            )
        };
        let ws = self.workspace.clone();
        let is_service = policy.provider.mode == ProviderMode::Service;
        let readonly = policy_error.is_some();
        let running_mode_label = match status["provider_mode"].as_str() {
            Some("service") => self.tr(cx, Key::Service),
            Some("local") => self.tr(cx, Key::Local),
            _ => {
                if is_service {
                    self.tr(cx, Key::Service)
                } else {
                    self.tr(cx, Key::Local)
                }
            }
        };
        let state_ready = status["state"] == "ready";
        let state_label = match status["state"].as_str() {
            Some("ready") => self.tr(cx, Key::Running),
            Some("draining") => self.tr(cx, Key::Stopping),
            Some("drain_failed") => self.tr(cx, Key::StopFailed),
            Some("uninitialized") => self.tr(cx, Key::Uninitialized),
            Some("stopped") => self.tr(cx, Key::Stopped),
            _ => self.tr(cx, Key::Connecting),
        };
        let active_count = status["active"].as_u64().unwrap_or_default();

        // Card 1: Read-only runtime status overview + service stop controls (service mode only).
        let mut overview = section_card(theme, glass, self.tr(cx, Key::RuntimeOverview)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().size(px(8.)).rounded_full().bg(rgb(if state_ready {
                            theme.state_done
                        } else {
                            theme.state_blocked
                        })))
                        .child(
                            div()
                                .text_size(px(TEXT_MD))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(theme.text_primary))
                                .child(format!("{running_mode_label} · {state_label}")),
                        ),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(theme.text_secondary))
                        .child(format!(
                            "{}: {active_count}",
                            self.tr(cx, Key::ActiveTerminalsLabel)
                        )),
                ),
        );
        if pending_mode {
            overview = overview.child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.state_blocked))
                    .child(self.tr(cx, Key::ModeChangePendingUntilThis)),
            );
        }
        if status["drain"] == "wait" {
            let remaining = status["active"].as_u64().unwrap_or_default();
            let ws_cancel = ws.clone();
            let ws_term = ws.clone();
            overview = overview
                .child(div().h(px(1.)).bg(glass.border_subtle(theme)))
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(theme.state_blocked))
                        .child(format!(
                            "{} · {remaining}",
                            self.tr(cx, Key::WaitingForTerminalsToExit)
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .id("set-stop-cancel")
                                .cursor_pointer()
                                .px_2p5()
                                .py_1()
                                .rounded(px(RADIUS_CTRL))
                                .border_1()
                                .border_color(glass.border_strong(theme))
                                .bg(glass.card_bg(theme))
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(theme.text_primary))
                                .hover(move |s| s.bg(glass.hover_overlay(theme)))
                                .child(self.tr(cx, Key::CancelWait))
                                .on_click(move |_, _, cx| {
                                    ws_cancel.update(cx, |v, _| {
                                        v.send.send(Command::Action(Action::StopCancel));
                                    });
                                }),
                        )
                        .child(
                            div()
                                .id("set-stop-terminate")
                                .cursor_pointer()
                                .px_2p5()
                                .py_1()
                                .rounded(px(RADIUS_CTRL))
                                .border_1()
                                .border_color(crate::theme::with_alpha(theme.state_error, 0.35))
                                .bg(crate::theme::with_alpha(theme.state_error, 0.14))
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(theme.state_error))
                                .child(self.tr(cx, Key::TerminateAllWorkAndStop))
                                .on_click(move |_, _, cx| {
                                    ws_term.update(cx, |v, _| {
                                        v.send.send(Command::Action(Action::StopTerminate));
                                    });
                                }),
                        ),
                );
        } else if status["provider_mode"] == "service" && status["state"] == "ready" {
            let ws_stop = ws.clone();
            overview = overview
                .child(div().h(px(1.)).bg(glass.border_subtle(theme)))
                .child(
                    div()
                        .id("set-stop-wait")
                        .cursor_pointer()
                        .self_start()
                        .px_2p5()
                        .py_1()
                        .rounded(px(RADIUS_CTRL))
                        .border_1()
                        .border_color(glass.border_strong(theme))
                        .bg(glass.card_bg(theme))
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(theme.text_primary))
                        .hover(move |s| s.bg(glass.hover_overlay(theme)))
                        .child(self.tr(cx, Key::StopServiceWhenWorkEnds))
                        .on_click(move |_, _, cx| {
                            ws_stop.update(cx, |v, _| {
                                v.send.send(Command::Action(Action::StopWait));
                            });
                        }),
                );
        } else if status["provider_mode"] == "local" {
            overview = overview
                .child(div().h(px(1.)).bg(glass.border_subtle(theme)))
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(theme.text_secondary))
                        .child(self.tr(cx, Key::LocalModeNoStopHint)),
                );
        }

        // Card 2: Mode selector (Segmented) with inline confirmation + policy toggles.
        let mut card = section_card(theme, glass, self.tr(cx, Key::Provider));
        if let Some(err) = policy_error {
            card = card.child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.state_error))
                    .child(format!(
                        "{} · {err}",
                        self.tr(cx, Key::InvalidPolicyTomlSettingsAre)
                    )),
            );
        }
        let mode_policy = policy.clone();
        let mode_seg = SegmentedControl::new(
            "provider-mode-seg",
            if is_service { "service" } else { "local" },
        )
        .size(ControlSize::Sm)
        .segment("local", self.tr(cx, Key::Local), None)
        .segment("service", self.tr(cx, Key::Service), None)
        .on_change(cx.listener(move |this, val: &gpui::SharedString, _, cx| {
            if readonly {
                return;
            }
            let next_service = val.as_ref() == "service";
            if next_service == is_service {
                this.pending_mode_confirm = None;
            } else {
                let mut next = mode_policy.clone();
                next.provider.mode = if next_service {
                    ProviderMode::Service
                } else {
                    ProviderMode::Local
                };
                this.pending_mode_confirm = Some((rev, next, next_service));
            }
            cx.notify();
        }));
        card = card.child(setting_line(
            theme,
            self.tr(cx, Key::StartupMode),
            Some(self.tr(cx, Key::StartupModeDesc)),
            mode_seg,
        ));
        if let Some((confirm_rev, confirm_policy, target_is_service)) =
            self.pending_mode_confirm.clone()
        {
            let target_name = if target_is_service {
                self.tr(cx, Key::Service)
            } else {
                self.tr(cx, Key::Local)
            };
            let ws_apply = ws.clone();
            card = card.child(
                div()
                    .rounded(px(RADIUS_CTRL))
                    .border_1()
                    .border_color(crate::theme::with_alpha(theme.state_blocked, 0.35))
                    .bg(crate::theme::with_alpha(theme.state_blocked, 0.10))
                    .p_2p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(theme.text_primary))
                            .child(format!(
                                "{target_name} · {}",
                                self.tr(cx, Key::ConfirmModeSwitchDesc)
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                div()
                                    .id("cancel-mode-inline")
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(RADIUS_CTRL))
                                    .border_1()
                                    .border_color(glass.border_strong(theme))
                                    .bg(glass.card_bg(theme))
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(theme.text_primary))
                                    .hover(move |s| s.bg(glass.hover_overlay(theme)))
                                    .child(self.tr(cx, Key::Cancel))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pending_mode_confirm = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("confirm-mode-inline")
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(RADIUS_CTRL))
                                    .border_1()
                                    .border_color(crate::theme::with_alpha(
                                        theme.accent_primary,
                                        0.5,
                                    ))
                                    .bg(glass.selected_fill(theme))
                                    .text_size(px(TEXT_SM))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(theme.accent_primary))
                                    .hover(move |s| s.bg(glass.hover_overlay(theme)))
                                    .child(self.tr(cx, Key::ConfirmSwitch))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pending_mode_confirm = None;
                                        ws_apply.update(cx, |v, _| {
                                            v.send.send(Command::Action(Action::PolicyUpdate {
                                                expected_rev: confirm_rev,
                                                policy: confirm_policy.clone(),
                                            }));
                                        });
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        let ws_cli = ws.clone();
        let p_cli = policy.clone();
        card = card.child(setting_line(
            theme,
            self.tr(cx, Key::CliWorkspaceAccess),
            Some(self.tr(cx, Key::CliWorkspaceAccessDesc)),
            Switch::new("policy-cli", policy.access.cli_workspace_api && !readonly).on_change(
                move |on, _, cx| {
                    if readonly {
                        return;
                    }
                    let mut next = p_cli.clone();
                    next.access.cli_workspace_api = on;
                    ws_cli.update(cx, |v, _| {
                        v.send.send(Command::Action(Action::PolicyUpdate {
                            expected_rev: rev,
                            policy: next.clone(),
                        }));
                    });
                },
            ),
        ));

        let ws_res = ws.clone();
        let p_res = policy.clone();
        card = card.child(setting_line(
            theme,
            self.tr(cx, Key::RestoreWorkspaceLayout),
            Some(self.tr(cx, Key::RestoreWorkspaceLayoutDesc)),
            Switch::new("policy-restore", policy.recovery.restore_workspace_layout).on_change(
                move |on, _, cx| {
                    if readonly {
                        return;
                    }
                    let mut next = p_res.clone();
                    next.recovery.restore_workspace_layout = on;
                    ws_res.update(cx, |v, _| {
                        v.send.send(Command::Action(Action::PolicyUpdate {
                            expected_rev: rev,
                            policy: next.clone(),
                        }));
                    });
                },
            ),
        ));

        if cfg!(windows) {
            let p_tray = policy.clone();
            let ws_tray = ws.clone();
            card = card.child(setting_line(
                theme,
                self.tr(cx, Key::ServiceTrayIcon),
                None,
                Switch::new("policy-tray", policy.service_ui.show_tray_icon).on_change(
                    move |on, _, cx| {
                        if readonly {
                            return;
                        }
                        let mut next = p_tray.clone();
                        next.service_ui.show_tray_icon = on;
                        ws_tray.update(cx, |v, _| {
                            v.send.send(Command::Action(Action::PolicyUpdate {
                                expected_rev: rev,
                                policy: next.clone(),
                            }));
                        });
                    },
                ),
            ));
        }

        // Card 3: Standalone persistent Terminal Control card (in-place Hand back <-> Take over).
        let mut controls = section_card(theme, glass, self.tr(cx, Key::TerminalControl)).child(
            div()
                .text_size(px(TEXT_SM))
                .text_color(rgb(theme.text_secondary))
                .child(self.tr(cx, Key::TerminalControlDesc)),
        );
        if control_rows.is_empty() {
            controls = controls.child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.text_secondary))
                    .child(self.tr(cx, Key::NoActiveTerminals)),
            );
        } else {
            for (target, label, owner) in control_rows {
                use crate::shell::panes::ControlOwner;
                let (icon, badge, is_agent_side, enabled, hand_over) = match &owner {
                    ControlOwner::LocalOnly => (
                        ely_gpui_component::primitives::IconName::User,
                        self.tr(cx, Key::LocalOnly).to_owned(),
                        false,
                        false,
                        false,
                    ),
                    ControlOwner::UserLocked => (
                        ely_gpui_component::primitives::IconName::User,
                        self.tr(cx, Key::UserLocked).to_owned(),
                        false,
                        true,
                        true,
                    ),
                    ControlOwner::WaitingForAgent => (
                        ely_gpui_component::primitives::IconName::Bot,
                        self.tr(cx, Key::WaitingForAgent).to_owned(),
                        true,
                        true,
                        false,
                    ),
                    ControlOwner::Agent { label: name } => (
                        ely_gpui_component::primitives::IconName::Bot,
                        name.clone(),
                        true,
                        true,
                        false,
                    ),
                };
                let btn_label = if !enabled {
                    self.tr(cx, Key::NoExternalControl)
                } else if hand_over {
                    self.tr(cx, Key::HandOverControl)
                } else {
                    self.tr(cx, Key::TakeOver)
                };
                let id_click = target.clone();
                let ws_btn = ws.clone();
                let action_btn = div()
                    .id(format!("set-ctrl-{target}"))
                    .flex_none()
                    .px_2p5()
                    .py_1()
                    .rounded(px(RADIUS_CTRL))
                    .border_1()
                    .border_color(if enabled {
                        glass.border_strong(theme)
                    } else {
                        glass.border_subtle(theme)
                    })
                    .bg(glass.card_bg(theme))
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(if enabled {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    }))
                    .when(!enabled, |d| d.opacity(0.45))
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(glass.hover_overlay(theme)))
                            .on_click(move |_, _, cx| {
                                ws_btn.update(cx, |v, _| {
                                    if hand_over {
                                        v.send.send(Command::Action(Action::AccessHandback {
                                            target: id_click.clone(),
                                        }));
                                    } else {
                                        v.send.send(Command::TakeControl(id_click.clone()));
                                    }
                                });
                            })
                    })
                    .child(btn_label);
                controls = controls.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    ely_gpui_component::primitives::Icon::new(icon)
                                        .size(ely_gpui_component::theme::IconSize::Xs)
                                        .color(rgb(if is_agent_side {
                                            theme.accent_primary
                                        } else {
                                            theme.text_primary
                                        })),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(TEXT_SM))
                                        .text_color(rgb(theme.text_primary))
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .py(px(1.))
                                        .rounded(px(RADIUS_BADGE))
                                        .bg(glass.hover_overlay(theme))
                                        .text_size(px(11.))
                                        .text_color(rgb(theme.text_secondary))
                                        .child(badge),
                                ),
                        )
                        .child(action_btn),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(page_title(self.tr(cx, Key::ProviderAndSecurity)))
            .child(overview)
            .child(card)
            .child(controls)
    }
}
