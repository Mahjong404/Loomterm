//! Desktop display preferences are independent of Provider policy. Every
//! policy click carries the exact revision whose value the user saw.
use crate::{Command, WorkspaceView};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, relative, rgb, rgba,
};
use loom_core::ProviderMode;
use loom_protocol::Action;
use serde::{Deserialize, Serialize};

mod about;
mod updates;
pub(crate) use updates::Updates;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub chinese: bool,
    pub reduced_motion: bool,
    pub single_line: bool,
    pub fields: [bool; 5],
    pub pinned: bool,
    pub automatic_updates: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            chinese: false,
            reduced_motion: false,
            single_line: false,
            fields: [true; 5],
            pinned: false,
            automatic_updates: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Setting {
    Language,
    Reduce,
    Single,
    Pin,
    Field(usize),
    Updates,
    Mode,
    Cli,
    Restore,
    Tray,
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
        div()
            .id(id.into())
            .cursor_pointer()
            .rounded(px(7.))
            .px_2()
            .py_1()
            .text_color(rgb(colors.accent_primary))
            .bg(rgb(colors.accent_selected))
            .hover(move |d| d.bg(rgb(colors.border_subtle)))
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
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgba(0x080a124f))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(relative(0.95))
                    .max_w(px(610.))
                    .max_h(relative(0.94))
                    .rounded(px(15.))
                    .p_3()
                    .gap_2()
                    .bg(rgb(self.theme.bg_window))
                    .text_color(rgb(self.theme.text_primary))
                    .text_size(px(13.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_shrink_0()
                            .child(div().text_lg().child(title))
                            .child(close),
                    )
                    .child(div().id(id).min_h_0().overflow_y_scroll().child(body)),
            )
            .into_any_element()
    }

    pub(crate) fn sheet_card(&self) -> Div {
        div()
            .rounded(px(11.))
            .bg(rgb(self.theme.bg_surface))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_shrink_0()
    }

    fn setting_row(
        &self,
        key: Setting,
        label: &'static str,
        state: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let policy_setting = matches!(
            key,
            Setting::Mode | Setting::Cli | Setting::Restore | Setting::Tray
        );
        let value = match key {
            Setting::Language => self.tr(crate::i18n::Key::English),
            Setting::Mode if state => self.tr(crate::i18n::Key::Service),
            Setting::Mode => self.tr(crate::i18n::Key::Local),
            _ if state => self.tr(crate::i18n::Key::On),
            _ => self.tr(crate::i18n::Key::Off),
        };
        let row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(label);
        if policy_setting && self.data.policy_error.is_some() {
            return row.child(
                div()
                    .text_color(rgb(self.theme.text_secondary))
                    .child(value),
            );
        }
        let rev = self.data.policy_rev;
        row.child(self.sheet_button(label, value, cx, move |this, cx| {
            let prefs = &mut this.prefs;
            match key {
                Setting::Language => prefs.chinese = !prefs.chinese,
                Setting::Reduce => prefs.reduced_motion = !prefs.reduced_motion,
                Setting::Single => prefs.single_line = !prefs.single_line,
                Setting::Pin => prefs.pinned = !prefs.pinned,
                Setting::Field(index) => prefs.fields[index] = !prefs.fields[index],
                Setting::Updates => {
                    prefs.automatic_updates = !prefs.automatic_updates;
                    if prefs.automatic_updates {
                        this.check_updates(false, cx)
                    }
                }
                setting => {
                    if this.data.policy_rev != rev || this.data.policy_error.is_some() {
                        return;
                    }
                    let mut policy = this.data.policy.clone();
                    match setting {
                        Setting::Mode => {
                            policy.provider.mode = if state {
                                ProviderMode::Local
                            } else {
                                ProviderMode::Service
                            };
                            this.confirm_mode(rev, policy);
                            return;
                        }
                        Setting::Cli => policy.access.cli_workspace_api = !state,
                        Setting::Restore => policy.recovery.restore_workspace_layout = !state,
                        Setting::Tray => policy.service_ui.show_tray_icon = !state,
                        _ => unreachable!(),
                    }
                    this.send.send(Command::Action(Action::PolicyUpdate {
                        expected_rev: rev,
                        policy,
                    }));
                }
            }
        }))
    }

    pub(crate) fn settings_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let data = &self.data;
        let p = &data.policy;
        let mut policy = self.sheet_card().child(self.tr(crate::i18n::Key::Provider));
        if let Some(err) = &data.policy_error {
            policy = policy.child(div().text_color(rgb(self.theme.state_error)).child(format!(
                "{} · {err}",
                self.tr(crate::i18n::Key::InvalidPolicyTomlSettingsAre)
            )));
        }
        policy = policy.child(self.setting_row(
            Setting::Mode,
            self.tr(crate::i18n::Key::StartupMode),
            p.provider.mode == ProviderMode::Service,
            cx,
        ));
        if !data.status["pending_mode"].is_null() {
            policy = policy.child(
                div()
                    .text_color(rgb(self.theme.state_blocked))
                    .child(self.tr(crate::i18n::Key::ModeChangePendingUntilThis)),
            );
        }
        policy = policy
            .child(self.setting_row(
                Setting::Cli,
                self.tr(crate::i18n::Key::CliWorkspaceAccess),
                p.access.cli_workspace_api && data.policy_error.is_none(),
                cx,
            ))
            .child(self.setting_row(
                Setting::Restore,
                self.tr(crate::i18n::Key::RestoreWorkspaceLayout),
                p.recovery.restore_workspace_layout,
                cx,
            ));
        if cfg!(windows) {
            policy = policy.child(self.setting_row(
                Setting::Tray,
                self.tr(crate::i18n::Key::ServiceTrayIcon),
                p.service_ui.show_tray_icon,
                cx,
            ));
        }
        let mut display = self
            .sheet_card()
            .child(self.tr(crate::i18n::Key::Appearance))
            .child(self.setting_row(
                Setting::Language,
                self.tr(crate::i18n::Key::Language),
                self.prefs.chinese,
                cx,
            ))
            .child(self.setting_row(
                Setting::Reduce,
                self.tr(crate::i18n::Key::ReduceMotion),
                self.prefs.reduced_motion,
                cx,
            ))
            .child(self.setting_row(
                Setting::Pin,
                self.tr(crate::i18n::Key::AlwaysShowPaneTitles),
                self.prefs.pinned,
                cx,
            ))
            .child(self.setting_row(
                Setting::Single,
                self.tr(crate::i18n::Key::SingleLineSidebar),
                self.prefs.single_line,
                cx,
            ));
        for (index, label) in [
            self.tr(crate::i18n::Key::AgentIcons),
            self.tr(crate::i18n::Key::TabTitles),
            self.tr(crate::i18n::Key::WorkingDirectories),
            self.tr(crate::i18n::Key::AgentStatus),
            self.tr(crate::i18n::Key::UnreadIndicators),
        ]
        .into_iter()
        .enumerate()
        {
            display = display.child(self.setting_row(
                Setting::Field(index),
                label,
                self.prefs.fields[index],
                cx,
            ));
        }
        let close = self.sheet_button(
            "settings-close",
            self.tr(crate::i18n::Key::Close),
            cx,
            |this, _| this.settings_open = false,
        );
        self.sheet(
            "settings-scroll",
            self.tr(crate::i18n::Key::Settings),
            close,
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(policy)
                .child(display)
                .child(self.about_page(cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_preferences_keep_automatic_release_checks_opt_in() {
        let old: Preferences = serde_json::from_str(r#"{"chinese":true}"#).unwrap();
        assert!(old.chinese);
        assert!(!old.automatic_updates);
        assert_eq!(old.fields, [true; 5]);
    }
}
