use super::*;
use crate::ui_tokens::{
    POPOVER_MS, RADIUS_BADGE, RADIUS_CARD, RADIUS_CTRL, TEXT_MD, TEXT_SM, modal_scrim,
    popover_surface, spring_soft,
};
use ely_gpui_component::{
    primitives::{Icon, IconName, Tooltip},
    shell::{WindowControls, drag_region},
    theme::IconSize,
};
use gpui::{Animation, AnimationExt, ElementId, Stateful};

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
            .w(px(if self.shell.narrow() { 26. } else { 30. }))
            .h(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(7.))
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
            .h(px(40.))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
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
            // Split button: "+" launches default shell, "⌄" opens detected shell picker.
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded(px(7.))
                    .child(
                        div()
                            .id("new-tab")
                            .h(px(28.))
                            .w(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded_l(px(7.))
                            .tooltip(Tooltip::text(self.tr(crate::i18n::Key::NewTerminalLabel)))
                            .hover(move |s| s.bg(glass.hover_overlay(t)))
                            .child(
                                Icon::new(IconName::Plus)
                                    .size(IconSize::Sm)
                                    .color(rgb(t.text_primary)),
                            )
                            .on_click(cx.listener(|view, _, _, _| view.launch_here(None, None))),
                    )
                    .child(
                        div()
                            .id("shell-picker")
                            .h(px(28.))
                            .w(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded_r(px(7.))
                            .tooltip(Tooltip::text(self.tr(crate::i18n::Key::SelectShell)))
                            .when(self.shell_menu_open, |s| s.bg(glass.selected_fill(t)))
                            .hover(move |s| s.bg(glass.hover_overlay(t)))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::Xs)
                                    .color(rgb(t.text_secondary)),
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                let open = !view.shell_menu_open;
                                view.dismiss_popups();
                                view.shell_menu_open = open;
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    ),
            )
            // Drag region occupies free space only.
            .child(
                drag_region("title-drag", window, cx)
                    .h_full()
                    .flex_1()
                    .min_w(px(10.)),
            )
            // Permanent security entrypoint: quiet icon when 0/0, badge when active.
            .child(
                div()
                    .id("security")
                    .flex()
                    .gap_1()
                    .h(px(28.))
                    .px(px(if active_security { 7. } else { 6. }))
                    .items_center()
                    .cursor_pointer()
                    .rounded(px(7.))
                    .text_size(px(11.))
                    .tooltip(Tooltip::text(sec_tip))
                    .when(active_security, |d| {
                        d.bg(if pending > 0 {
                            crate::theme::with_alpha(t.state_blocked, 0.18)
                        } else {
                            glass.selected_fill(t)
                        })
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
                        } else if trusts > 0 {
                            t.accent_primary
                        } else {
                            t.text_secondary
                        },
                    )))
                    .when(active_security, |d| {
                        d.child(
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
                        )
                    }),
            );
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
            row = row.child(
                WindowControls::new("window-controls").on_close(move |window, cx| {
                    if view
                        .update(cx, |view, cx| view.may_close(cx))
                        .unwrap_or(true)
                    {
                        window.remove_window();
                    }
                }),
            );
        }
        row
    }

    pub(super) fn shell_picker_dropdown(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let mut menu = popover_surface(t, glass)
            .id("shell-dropdown")
            .absolute()
            .left(px(40.))
            .top(px(40.))
            .w(px(220.))
            .p_1p5()
            .flex()
            .flex_col()
            .gap(px(2.))
            .occlude()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(t.text_secondary))
                    .child(self.tr(crate::i18n::Key::SelectShell)),
            );
        let default_row = div()
            .id("shell-opt-default")
            .px_2()
            .py_1p5()
            .rounded(px(RADIUS_BADGE))
            .cursor_pointer()
            .text_size(px(TEXT_MD))
            .hover(move |s| s.bg(glass.hover_overlay(t)))
            .child(self.tr(crate::i18n::Key::NewTabInHome))
            .on_click(cx.listener(|view, _, _, cx| {
                view.dismiss_popups();
                view.launch_here(None, None);
                cx.notify();
            }));
        menu = menu.child(default_row);
        for shell in &self.env.shells {
            let id = shell.id.clone();
            let name = shell.name.clone();
            let is_default = self.prefs.default_shell_id == shell.id;
            menu = menu.child(
                div()
                    .id(format!("shell-opt-{id}"))
                    .px_2()
                    .py_1p5()
                    .rounded(px(RADIUS_BADGE))
                    .cursor_pointer()
                    .text_size(px(TEXT_MD))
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
        menu.with_animation(
            "shell-dd-enter",
            Animation::new(Duration::from_millis(POPOVER_MS)),
            |d, prog| {
                let s = spring_soft(prog);
                d.opacity(prog.clamp(0.0, 1.0)).top(px(40. - 6. * (1. - s)))
            },
        )
        .into_any_element()
    }

    pub(super) fn banner(&self, cx: &mut Context<Self>) -> Option<Div> {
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
        } else if let Some(error) = &self.data.error {
            bar = bar
                .bg(crate::theme::with_alpha(self.theme.state_error, 0.14))
                .child(
                    div()
                        .truncate()
                        .text_color(rgb(self.theme.state_error))
                        .child(error.clone()),
                );
        } else {
            return None;
        }
        Some(bar)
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
            let title = self.data.metadata[&target]["title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&target);
            bar = bar.child(div().flex_1().truncate().child(title.to_owned()));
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
        let (warning, accept) = match self.shell.confirm.as_ref() {
            Some(Confirm::Window) => (Key::CloseLoomtermAndEndAll, Key::Terminate),
            Some(Confirm::Pane { .. }) => (Key::TerminateTheTerminalInThis, Key::Terminate),
            Some(Confirm::Mode { policy, .. }) => {
                let message = if self.data.status["provider_mode"] == "local"
                    && policy.provider.mode == loom_core::ProviderMode::Service
                {
                    Key::LocalModeSwitchWarning
                } else {
                    Key::StartupModeSwitchWarning
                };
                (message, Key::SaveStartupMode)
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
                    .w(px(360.))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.tr(warning))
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
                                            Some(Confirm::Mode { revision, policy }) => {
                                                v.send.send(Command::Action(Action::PolicyUpdate {
                                                    expected_rev: revision,
                                                    policy,
                                                }))
                                            }
                                            Some(Confirm::Pane { target, revision }) => {
                                                v.send.send(Command::Action(Action::PaneClose {
                                                    target,
                                                    terminate: true,
                                                    expected_layout_rev: revision,
                                                }))
                                            }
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
