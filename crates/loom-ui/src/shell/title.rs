use super::*;
use crate::{
    ui_tokens::{
        POPOVER_MS, RADIUS_BADGE, RADIUS_CARD, RADIUS_CTRL, TEXT_MD, TEXT_SM, clamp_popup_pos,
        modal_scrim, popover_surface, spring_soft,
    },
    window_controls::{TITLEBAR_BTN, TITLEBAR_H, window_controls},
};
use ely_gpui_component::{
    primitives::{Icon, IconName, Tooltip},
    shell::drag_region,
    theme::IconSize,
};
use gpui::{Animation, AnimationExt, ElementId, Stateful};
use std::rc::Rc;

impl WorkspaceView {
    pub(super) fn tool(
        &self,
        id: impl Into<ElementId>,
        icon: IconName,
        name: &'static str,
        selected: bool,
    ) -> Stateful<Div> {
        let t = self.theme;
        let glass = self.glass();
        div()
            .id(id)
            .w(px(if self.shell.narrow() {
                28.
            } else {
                TITLEBAR_BTN
            }))
            .h(px(TITLEBAR_BTN))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(RADIUS_CTRL))
            .tooltip(Tooltip::text(name))
            .when(selected, |s| s.bg(glass.selected_fill(t)))
            .hover(move |s| s.bg(glass.hover_overlay(t)))
            .child(Icon::new(icon).size(IconSize::Sm).color(rgb(if selected {
                t.accent_primary
            } else {
                t.text_primary
            })))
    }

    pub(super) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let trusts = self.data.access["trusts"].as_array().map_or(0, Vec::len);
        let pending = self.data.access["approvals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["decision"] == "pending")
            .count();
        let active_security = trusts > 0 || pending > 0;
        let sec_tip = if active_security {
            format!(
                "{} ({trusts} · {pending} {})",
                self.tr(crate::i18n::Key::Security),
                self.tr(crate::i18n::Key::Pending)
            )
        } else {
            self.tr(crate::i18n::Key::Security).to_owned()
        };
        let t = self.theme;
        let glass = self.glass();
        let mut row = div()
            .h(px(TITLEBAR_H))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .px(px(8.))
            .gap(px(2.))
            .when(cfg!(target_os = "macos"), |s| s.pl(px(74.)))
            .child(
                self.tool(
                    "toggle-sidebar",
                    IconName::PanelLeft,
                    self.tr(crate::i18n::Key::ShowOrHideSidebar),
                    self.show_sidebar,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.show_sidebar = !view.show_sidebar;
                    if view.show_sidebar && view.shell.narrow() {
                        view.close_panel();
                    }
                    cx.notify();
                })),
            )
            // Drag region occupies free space only (SplitButton moved to sidebar top).
            .child(
                drag_region("title-drag", window, cx)
                    .h_full()
                    .flex_1()
                    .min_w(px(10.)),
            )
            // Security shield appears only when trusts or pending approvals exist (0/0 stays hidden).
            .when(active_security, |r| {
                r.child(
                    div()
                        .id("security")
                        .flex()
                        .gap_1()
                        .h(px(TITLEBAR_BTN))
                        .when(pending == 0 && trusts == 0, |d| d.w(px(TITLEBAR_BTN)))
                        .px(px(8.))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .rounded(px(RADIUS_CTRL))
                        .text_size(px(11.))
                        .tooltip(Tooltip::text(sec_tip))
                        .bg(if pending > 0 {
                            crate::theme::with_alpha(t.state_blocked, 0.18)
                        } else {
                            glass.selected_fill(t)
                        })
                        .hover(move |s| s.bg(glass.hover_overlay(t)))
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.dismiss_popups();
                            view.security_open = true;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Shield).size(IconSize::Sm).color(rgb(
                            if pending > 0 {
                                t.state_blocked
                            } else {
                                t.accent_primary
                            },
                        )))
                        .child(
                            div()
                                .text_color(rgb(if pending > 0 {
                                    t.state_blocked
                                } else {
                                    t.accent_primary
                                }))
                                .child(if pending > 0 {
                                    format!("{pending} {}", self.tr(crate::i18n::Key::Pending))
                                } else {
                                    format!("{trusts}")
                                }),
                        ),
                )
            });
        for (git, icon, tip) in [
            (false, IconName::Folder, self.tr(crate::i18n::Key::Files)),
            (
                true,
                IconName::GitBranch,
                self.tr(crate::i18n::Key::GitStatus),
            ),
        ] {
            let active = self.show_right && self.panel.git == git;
            row = row.child(
                self.tool(if git { "git" } else { "files" }, icon, tip, active)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.dismiss_popups();
                        if active {
                            view.close_panel();
                        } else {
                            view.open_panel(git);
                        }
                        cx.notify();
                    })),
            );
        }
        row = row.child(
            self.tool(
                "settings",
                IconName::Settings,
                self.tr(crate::i18n::Key::Settings),
                false,
            )
            .on_click(cx.listener(|view, _, _, cx| {
                view.dismiss_popups();
                view.open_settings_window(cx);
            })),
        );
        if !cfg!(target_os = "macos") {
            let view = cx.weak_entity();
            let max_label = if window.is_maximized() {
                self.tr(crate::i18n::Key::RestoreWindow)
            } else {
                self.tr(crate::i18n::Key::MaximizeWindow)
            };
            row = row
                .child(
                    div()
                        .mx(px(4.))
                        .w(px(1.))
                        .h(px(16.))
                        .bg(glass.border_subtle(t)),
                )
                .child(window_controls(
                    "window-controls",
                    t,
                    glass,
                    window.is_maximized(),
                    [
                        self.tr(crate::i18n::Key::MinimizeWindow),
                        max_label,
                        self.tr(crate::i18n::Key::Close),
                    ],
                    Rc::new(move |window, cx| {
                        if view
                            .update(cx, |view, cx| view.may_close(cx))
                            .unwrap_or(true)
                        {
                            window.remove_window();
                        }
                    }),
                ));
        }
        row
    }

    pub(super) fn choose_folder_for_new_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.choosing_folder {
            return;
        }
        self.choosing_folder = true;
        let prompt = self.tr(crate::i18n::Key::ChooseFolderNewSession).to_owned();
        let selected = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = selected.await;
            let _ = view.update_in(cx, |this, _, cx| {
                this.choosing_folder = false;
                if let Ok(Ok(Some(mut paths))) = result
                    && let Some(dir) = paths.pop()
                    && dir.is_dir()
                {
                    this.launch_in_dir(dir, None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn shell_picker_dropdown(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let vp = window.viewport_size();
        let menu_w = 220.0_f32;
        let est_h = (12.0 + self.env.shells.len().max(1) as f32 * 30.0 + 38.0).min(400.0);
        let (raw_x, raw_y) = match self.shell.shell_btn_bounds {
            Some(b) => (f32::from(b.origin.x), f32::from(b.bottom()) + 4.0),
            None => (14.0, 88.0),
        };
        let (left_x, top_y) = clamp_popup_pos(
            raw_x,
            raw_y,
            menu_w,
            est_h,
            f32::from(vp.width),
            f32::from(vp.height),
        );
        let mut menu = popover_surface(t, glass)
            .id("shell-dropdown")
            .absolute()
            .left(px(left_x))
            .top(px(top_y))
            .w(px(menu_w))
            .p_1p5()
            .flex()
            .flex_col()
            .gap(px(2.))
            .occlude();
        for shell in &self.env.shells {
            let id = shell.id.clone();
            let name = shell.name.clone();
            let is_default = self.prefs.default_shell_id == shell.id;
            menu = menu.child(
                div()
                    .id(format!("shell-opt-{id}"))
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(RADIUS_BADGE))
                    .cursor_pointer()
                    .text_size(px(self.prefs.ui_font_size - 1.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(is_default, |d| d.bg(glass.selected_fill(t)))
                    .hover(move |s| s.bg(glass.hover_overlay(t)))
                    .child(div().truncate().child(name))
                    .when(is_default, |d| {
                        d.child(
                            div()
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(t.accent_primary))
                                .child("•"),
                        )
                    })
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.dismiss_popups();
                        view.launch_here(None, Some(id.as_str()));
                        cx.notify();
                    })),
            );
        }
        menu = menu
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .child(
                div()
                    .id("shell-opt-choose-folder")
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(RADIUS_BADGE))
                    .cursor_pointer()
                    .text_size(px(self.prefs.ui_font_size - 1.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .hover(move |s| s.bg(glass.hover_overlay(t)))
                    .child(
                        Icon::new(IconName::FolderOpen)
                            .size(IconSize::Xs)
                            .color(rgb(t.text_secondary)),
                    )
                    .child(
                        div()
                            .truncate()
                            .child(self.tr(crate::i18n::Key::ChooseFolderNewSession)),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.dismiss_popups();
                        view.choose_folder_for_new_session(window, cx);
                        cx.notify();
                    })),
            );
        menu.with_animation(
            "shell-dd-enter",
            Animation::new(Duration::from_millis(POPOVER_MS)),
            move |d, prog| {
                let s = spring_soft(prog);
                d.opacity(prog.clamp(0.0, 1.0))
                    .top(px(top_y - 6. * (1. - s)))
            },
        )
        .into_any_element()
    }

    pub(super) fn stop_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let status = &self.data.status;
        let waiting = status["drain"] == "wait" || status["state"] == "drain_failed";
        let mut bar = div()
            .flex_none()
            .flex()
            .gap_2()
            .w_full()
            .min_h(px(30.))
            .px_2()
            .mb_1()
            .rounded(px(8.))
            .items_center()
            .bg(crate::theme::with_alpha(self.theme.state_blocked, 0.14))
            .text_size(px(12.))
            .text_color(rgb(self.theme.state_blocked));
        if waiting {
            let progress = if status["state"] == "drain_failed" {
                self.tr(crate::i18n::Key::StopFailed)
            } else {
                self.tr(crate::i18n::Key::WaitingForTerminals)
            };
            let active = status["active"].as_u64().unwrap_or_default();
            bar = bar
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .child(format!("{progress} · {active}")),
                )
                .child(self.sheet_button(
                    "cancel-stop",
                    self.tr(crate::i18n::Key::CancelWait),
                    cx,
                    |view, _| {
                        view.send.send(Command::Action(Action::StopCancel));
                    },
                ))
                .child(self.sheet_button(
                    "stop-now",
                    self.tr(crate::i18n::Key::TerminateAll),
                    cx,
                    |view, _| {
                        view.send.send(Command::Action(Action::StopTerminate));
                    },
                ));
        } else {
            return None;
        }
        Some(bar)
    }

    pub(super) fn error_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let error = self.data.error.as_ref()?;
        if self.shell.error_hidden
            || self.data.status["drain"] == "wait"
            || self.data.status["state"] == "drain_failed"
        {
            return None;
        }
        let retry = self.prefs_save_failed || error.contains("desktop_preferences");
        Some(
            popover_surface(self.theme, self.glass())
                .absolute()
                .top(px(TITLEBAR_H + 6.))
                .right(px(14.))
                .max_w(gpui::relative(0.85))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .text_size(px(TEXT_SM))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(self.theme.state_error))
                        .child(error.clone()),
                )
                .when(retry, |d| {
                    d.child(self.sheet_button(
                        "retry-save-prefs",
                        self.tr(crate::i18n::Key::Retry),
                        cx,
                        |view, _| view.retry_save_prefs(),
                    ))
                })
                .child(self.sheet_button(
                    "dismiss-error",
                    self.tr(crate::i18n::Key::Close),
                    cx,
                    |view, _| view.shell.error_hidden = true,
                )),
        )
    }

    pub(super) fn status_bar(&self) -> Div {
        let status = &self.data.status;
        let mode = match status["provider_mode"].as_str() {
            Some("local") => self.tr(crate::i18n::Key::Local),
            Some("service") => self.tr(crate::i18n::Key::Service),
            _ => self.tr(crate::i18n::Key::ProviderLabel),
        };
        let state = match status["state"].as_str() {
            Some("ready") => self.tr(crate::i18n::Key::Running),
            Some("draining") => self.tr(crate::i18n::Key::Stopping),
            Some("drain_failed") => self.tr(crate::i18n::Key::StopFailed),
            Some("uninitialized") => self.tr(crate::i18n::Key::Uninitialized),
            Some("stopped") => self.tr(crate::i18n::Key::Stopped),
            None if self.data.error.is_none() => self.tr(crate::i18n::Key::Connecting),
            _ => self.tr(crate::i18n::Key::Unavailable),
        };
        let mut bar = div()
            .flex()
            .items_center()
            .flex_none()
            .h(px(26.))
            .gap_2()
            .px_2()
            .text_size(px(11.))
            .text_color(rgb(self.theme.text_secondary))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().size(px(6.)).rounded_full().bg(rgb(
                        if status["state"] == "ready" {
                            self.theme.state_done
                        } else {
                            self.theme.state_blocked
                        },
                    )))
                    .child(format!("{mode} · {state}")),
            );
        if let Some(target) = self.active_target() {
            let meta = &self.data.metadata[&target];
            if let Some(title) = crate::sidebar::resolve_display_title(
                meta["title"].as_str(),
                meta["cwd"].as_str(),
                &target,
            ) {
                bar = bar.child(div().flex_1().truncate().child(title));
            } else {
                bar = bar.child(div().flex_1());
            }
            if let Some(frame) = self.data.frames.get(&target) {
                let g = &frame.grid;
                if !frame.control {
                    bar = bar.child(self.tr(crate::i18n::Key::ReadOnly));
                }
                bar = bar.child(format!("{} × {}", g.columns, g.lines));
            }
        }
        bar
    }

    pub(super) fn confirm_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::i18n::Key;
        let (warning, accept, detail) = match self.shell.confirm.as_ref() {
            Some(Confirm::Window) => (Key::CloseLoomtermAndEndAll, Key::Terminate, None),
            Some(Confirm::Pane { title, cwd, .. }) => {
                let info = if !title.is_empty() && !cwd.is_empty() {
                    Some(format!("{title} · {cwd}"))
                } else if !title.is_empty() {
                    Some(title.clone())
                } else {
                    None
                };
                (Key::TerminateTheTerminalInThis, Key::Terminate, info)
            }
            None => return div().into_any_element(),
        };
        let t = self.theme;
        let glass = self.glass();
        div()
            .id("close-guard")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(modal_scrim(0.45))
            .child(
                popover_surface(t, glass)
                    .rounded(px(RADIUS_CARD))
                    .w(px(380.))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.tr(warning))
                    .when_some(detail, |d, info| {
                        d.child(
                            div()
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(RADIUS_BADGE))
                                .bg(glass.hover_overlay(t))
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(t.text_secondary))
                                .truncate()
                                .child(info),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(self.sheet_button(
                                "cancel-close",
                                self.tr(crate::i18n::Key::Cancel),
                                cx,
                                |v, _| v.shell.confirm = None,
                            ))
                            .child(
                                div()
                                    .id("confirm-close")
                                    .rounded(px(RADIUS_CTRL))
                                    .border_1()
                                    .border_color(crate::theme::with_alpha(t.state_error, 0.35))
                                    .px_2p5()
                                    .py_1()
                                    .text_size(px(TEXT_MD))
                                    .cursor_pointer()
                                    .text_color(rgb(t.state_error))
                                    .bg(crate::theme::with_alpha(t.state_error, 0.14))
                                    .child(self.tr(accept))
                                    .on_click(cx.listener(|v, _, window, cx| {
                                        match v.shell.confirm.take() {
                                            Some(Confirm::Window) => window.remove_window(),
                                            Some(Confirm::Pane {
                                                target, revision, ..
                                            }) => v.send.send(Command::Action(Action::PaneClose {
                                                target,
                                                terminate: true,
                                                expected_layout_rev: revision,
                                            })),
                                            None => {}
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .with_animation(
                        "confirm-enter",
                        Animation::new(Duration::from_millis(POPOVER_MS)),
                        |d, prog| {
                            let s = spring_soft(prog);
                            d.opacity(prog.clamp(0.0, 1.0)).mt(px(8. * (1. - s)))
                        },
                    ),
            )
            .into_any_element()
    }
}
