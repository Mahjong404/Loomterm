//! Settings sections using unified 12px glass cards, 11/12/13px typography,
//! and Ely's spring-animated `SegmentedControl` slider indicators.
use super::SettingsWindow;
use crate::{
    Command,
    i18n::Key,
    shortcuts::cheatsheet,
    theme::{
        AgentStatusStyle, Backdrop, CursorKind, LayeredGlass, PaneHeaderMode, StartDirMode,
        ThemeMode, ThemeTokens, all_presets,
    },
    ui_tokens::{RADIUS_BADGE, RADIUS_CTRL, TEXT_BASE, TEXT_MD, TEXT_SM, unified_card},
};
use ely_gpui_component::{
    buttons::SegmentedControl,
    forms::{Slider, Switch},
    theme::ControlSize,
};
use gpui::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, px, rgb,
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

impl SettingsWindow {
    pub(super) fn appearance_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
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
            .segment("acrylic", "Acrylic", None);
        if supports_mica {
            bd_seg = bd_seg
                .segment("mica", "Mica", None)
                .segment("mica_alt", "Mica Alt", None);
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

        let pct = (prefs.background_opacity * 100.0).round() as i32;
        let ws_op = ws.clone();
        let op_slider = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().w(px(140.)).child(
                    Slider::new("win-opacity", f64::from(pct))
                        .range(40.0, 100.0)
                        .on_change(move |val, _, cx| {
                            ws_op.update(cx, |v, cx| {
                                v.prefs.background_opacity = (val as f32 / 100.0).clamp(0.40, 1.0);
                                cx.notify();
                            });
                        }),
                ),
            )
            .child(
                div()
                    .w(px(36.))
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.accent_primary))
                    .child(format!("{pct}%")),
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
                self.tr(cx, Key::WindowMaterial),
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

        let mut grid = div().flex().flex_wrap().gap_2();
        for preset in all_presets() {
            let id = preset.id;
            let active = if preset.tokens.is_dark {
                prefs.dark_theme == id
            } else {
                prefs.light_theme == id
            };
            let ws = ws.clone();
            let is_dark = preset.tokens.is_dark;
            grid = grid.child(
                div()
                    .id(format!("theme-pick-{id}"))
                    .w(px(164.))
                    .px_2p5()
                    .py_2()
                    .rounded(px(RADIUS_CTRL))
                    .border_1()
                    .border_color(if active {
                        rgb(theme.accent_primary)
                    } else {
                        glass.border_subtle(theme)
                    })
                    .bg(if active {
                        glass.floating_card_bg(theme)
                    } else {
                        glass.bg_window(theme)
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .hover(move |s| s.bg(glass.hover_overlay(theme)))
                    .child(
                        div()
                            .size(px(18.))
                            .flex_none()
                            .rounded(px(RADIUS_BADGE))
                            .border_1()
                            .border_color(rgb(preset.tokens.accent_primary))
                            .bg(rgb(preset.tokens.bg_terminal)),
                    )
                    .child(div().truncate().text_size(px(TEXT_SM)).child(preset.name))
                    .on_click(move |_, _, cx| {
                        ws.update(cx, |v, cx| {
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

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(page_title(self.tr(cx, Key::AppearanceAndMaterial)))
            .child(material_card)
            .child(section_card(theme, glass, self.tr(cx, Key::Themes)).child(grid))
    }

    pub(super) fn terminal_page(
        &self,
        theme: ThemeTokens,
        glass: LayeredGlass,
        cx: &mut Context<Self>,
    ) -> Div {
        let (prefs, shells) = {
            let ws = self.workspace.read(cx);
            (ws.prefs.clone(), ws.env.shells.clone())
        };
        let ws = self.workspace.clone();

        let mut shell_grp = div().flex().flex_wrap().gap_1p5();
        for shell in shells {
            let id = shell.id.clone();
            let active = prefs.default_shell_id == shell.id;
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
                        glass.floating_card_bg(theme)
                    } else {
                        glass.bg_window(theme)
                    })
                    .text_size(px(TEXT_MD))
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

        let ws_fs = ws.clone();
        let ws_lh = ws.clone();
        let fs_ctrl = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().w(px(130.)).child(
                    Slider::new("term-font-size", f64::from(prefs.font_size))
                        .range(10.0, 22.0)
                        .on_change(move |val, _, cx| {
                            ws_fs.update(cx, |v, cx| {
                                v.prefs.font_size = ((val as f32) * 2.0).round() / 2.0;
                                cx.notify();
                            });
                        }),
                ),
            )
            .child(
                div()
                    .w(px(40.))
                    .text_size(px(TEXT_SM))
                    .child(format!("{:.1}px", prefs.font_size)),
            );
        let lh_ctrl = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().w(px(130.)).child(
                    Slider::new("term-line-height", f64::from(prefs.line_height))
                        .range(1.15, 1.85)
                        .on_change(move |val, _, cx| {
                            ws_lh.update(cx, |v, cx| {
                                v.prefs.line_height = ((val as f32) * 20.0).round() / 20.0;
                                cx.notify();
                            });
                        }),
                ),
            )
            .child(
                div()
                    .w(px(40.))
                    .text_size(px(TEXT_SM))
                    .child(format!("{:.2}×", prefs.line_height)),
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
                    )),
            )
            .child(
                section_card(theme, glass, self.tr(cx, Key::TypographyAndCursor))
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
                        self.tr(cx, Key::CursorStyle),
                        None,
                        cur_seg,
                    )),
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
        let hdr_val = match prefs.pane_header_mode {
            PaneHeaderMode::Auto => "auto",
            PaneHeaderMode::Always => "always",
            PaneHeaderMode::FloatingPill => "pill",
            PaneHeaderMode::Off => "off",
        };
        let hdr_seg = SegmentedControl::new("seg-pane-header", hdr_val)
            .size(ControlSize::Sm)
            .segment("auto", self.tr(cx, Key::Auto), None)
            .segment("always", self.tr(cx, Key::Always), None)
            .segment("pill", self.tr(cx, Key::FloatingPill), None)
            .segment("off", self.tr(cx, Key::Off), None)
            .on_change(move |val, _, cx| {
                let next = match val.as_ref() {
                    "always" => PaneHeaderMode::Always,
                    "pill" => PaneHeaderMode::FloatingPill,
                    "off" => PaneHeaderMode::Off,
                    _ => PaneHeaderMode::Auto,
                };
                ws_hdr.update(cx, |v, cx| {
                    v.prefs.pane_header_mode = next;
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
            .on_change(move |val, _, cx| {
                let next = match val.as_ref() {
                    "lattice" => AgentStatusStyle::Lattice,
                    "matrix" => AgentStatusStyle::Matrix,
                    "pulse_bars" => AgentStatusStyle::PulseBars,
                    "status_rail" => AgentStatusStyle::StatusRail,
                    _ => AgentStatusStyle::Glyphs,
                };
                ws_style.update(cx, |v, cx| {
                    v.prefs.agent_status_style = next;
                    cx.notify();
                });
            });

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
                            .child(style_seg),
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
        let (policy, rev, policy_error, pending_mode) = {
            let ws = self.workspace.read(cx);
            (
                ws.data.policy.clone(),
                ws.data.policy_rev,
                ws.data.policy_error.clone(),
                !ws.data.status["pending_mode"].is_null(),
            )
        };
        let ws = self.workspace.clone();
        let is_service = policy.provider.mode == ProviderMode::Service;
        let readonly = policy_error.is_some();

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
        let mode_label = if is_service {
            self.tr(cx, Key::Service)
        } else {
            self.tr(cx, Key::Local)
        };
        let ws_mode = ws.clone();
        let mode_policy = policy.clone();
        card = card.child(setting_line(
            theme,
            self.tr(cx, Key::StartupMode),
            pending_mode.then(|| self.tr(cx, Key::ModeChangePendingUntilThis)),
            div()
                .id("toggle-provider-mode")
                .cursor_pointer()
                .px_2p5()
                .py_1()
                .rounded(px(RADIUS_CTRL))
                .border_1()
                .border_color(glass.border_strong(theme))
                .bg(glass.selected_fill(theme))
                .text_size(px(TEXT_MD))
                .text_color(rgb(theme.accent_primary))
                .child(mode_label)
                .on_click(move |_, _, cx| {
                    if readonly {
                        return;
                    }
                    let mut next = mode_policy.clone();
                    next.provider.mode = if is_service {
                        ProviderMode::Local
                    } else {
                        ProviderMode::Service
                    };
                    ws_mode.update(cx, |v, cx| {
                        v.confirm_mode(rev, next.clone());
                        cx.notify();
                    });
                }),
        ));

        let ws_cli = ws.clone();
        let p_cli = policy.clone();
        card = card.child(setting_line(
            theme,
            self.tr(cx, Key::CliWorkspaceAccess),
            None,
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
            None,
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
                        ws.update(cx, |v, _| {
                            v.send.send(Command::Action(Action::PolicyUpdate {
                                expected_rev: rev,
                                policy: next.clone(),
                            }));
                        });
                    },
                ),
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(page_title(self.tr(cx, Key::ProviderAndSecurity)))
            .child(card)
    }
}
