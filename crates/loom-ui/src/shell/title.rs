use super::*;
use ely_gpui_component::{
    primitives::{Icon, IconName, Tooltip},
    shell::{WindowControls, drag_region},
    theme::IconSize,
};
use gpui::{ElementId, Stateful};

impl WorkspaceView {
    pub(super) fn tool(
        &self,
        id: impl Into<ElementId>,
        icon: IconName,
        name: &'static str,
        selected: bool,
    ) -> Stateful<Div> {
        let t = self.theme;
        div()
            .id(id)
            .w(px(if self.shell.narrow() { 26. } else { 30. }))
            .h(px(29.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(7.))
            .tooltip(Tooltip::text(name))
            .when(selected, |s| s.bg(rgb(t.accent_selected)))
            .hover(move |s| s.bg(rgb(t.border_subtle)))
            .child(Icon::new(icon).size(IconSize::Sm).color(rgb(if selected {
                t.accent_primary
            } else {
                t.text_primary
            })))
    }

    pub(super) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let compact = window.viewport_size().width < px(610.);
        let trusts = self.data.access["trusts"].as_array().map_or(0, Vec::len);
        let pending = self.data.access["approvals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["decision"] == "pending")
            .count();
        let name = self.tr(crate::i18n::Key::Security);
        let label = if compact {
            format!("{trusts}/{pending}")
        } else {
            format!(
                "{name}  {trusts} · {pending} {}",
                self.tr(crate::i18n::Key::Pending)
            )
        };
        let t = self.theme;
        let mut row = div()
            .h(px(40.))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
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
            .child(
                self.tool(
                    "settings",
                    IconName::Settings,
                    self.tr(crate::i18n::Key::Settings),
                    self.settings_open,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.settings_open = true;
                    cx.notify();
                })),
            )
            .child(
                self.tool(
                    "new-tab",
                    IconName::Plus,
                    self.tr(crate::i18n::Key::NewTerminalLabel),
                    false,
                )
                .on_click(cx.listener(|view, _, _, _| view.launch_here(None))),
            )
            .child(
                self.tool(
                    "toggle-status",
                    IconName::PanelBottom,
                    self.tr(crate::i18n::Key::ShowOrHideStatusBar),
                    self.show_status,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.show_status = !view.show_status;
                    cx.notify();
                })),
            )
            // Ely registers WindowControlArea::Drag on this free space only.
            .child(
                drag_region("title-drag", window, cx)
                    .h_full()
                    .flex_1()
                    .min_w(px(10.)),
            )
            .child(
                div()
                    .id("security")
                    .flex()
                    .gap_1()
                    .h(px(29.))
                    .px(px(5.))
                    .items_center()
                    .cursor_pointer()
                    .rounded(px(7.))
                    .text_size(px(12.))
                    .tooltip(Tooltip::text(name))
                    .hover(move |s| s.bg(rgb(t.accent_selected)))
                    .on_click(cx.listener(|view, _, _, cx| {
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
                    .child(label),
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
                        if active {
                            view.close_panel();
                        } else {
                            view.open_panel(git);
                        }
                        cx.notify();
                    })),
            );
        }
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

    pub(super) fn banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let status = &self.data.status;
        let waiting = status["drain"] == "wait" || status["state"] == "drain_failed";
        let mut bar = div()
            .flex_none()
            .flex()
            .gap_2()
            .w_full()
            .min_h(px(32.))
            .items_center()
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
            bar = bar.child(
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
            .h(px(32.))
            .gap_2()
            .px_2()
            .text_size(px(12.))
            .text_color(rgb(self.theme.text_secondary))
            .child(format!("{mode} · {state}"));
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
        div()
            .id("close-guard")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x08081580))
            .child(
                div()
                    .rounded(px(11.))
                    .bg(rgb(t.bg_surface))
                    .w(px(340.))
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
                                    .rounded(px(7.))
                                    .px_2()
                                    .py_1()
                                    .cursor_pointer()
                                    .text_color(rgb(t.state_error))
                                    .bg(rgb(t.bg_window))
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
                    ),
            )
            .into_any_element()
    }
}
