//! Approval targets are immutable IDs from AccessStatus. No modal action
//! consults the current selection or directly resubmits a business request.
use crate::{Command, WorkspaceView};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, rgb,
};
use loom_protocol::Action;
use serde_json::Value;

fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn pending(access: &Value) -> impl Iterator<Item = &Value> {
    access["approvals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["decision"] == "pending")
}

fn allow_once(row: &Value) -> bool {
    matches!(text(row, "scope"), "output_snapshot" | "command_stream")
        && row["command_id"].as_str().is_some_and(|id| !id.is_empty())
}

impl WorkspaceView {
    fn scope_label(&self, row: &Value) -> &'static str {
        match text(row, "scope") {
            "output_snapshot" => self.tr(crate::i18n::Key::ReadOneFrozenCommandSnapshot),
            "command_stream" => self.tr(crate::i18n::Key::FollowASingleCommandUntil),
            "send" => self.tr(crate::i18n::Key::SendInput),
            "run" => self.tr(crate::i18n::Key::RunACommand),
            "kill" => self.tr(crate::i18n::Key::TerminateAProcess),
            _ => self.tr(crate::i18n::Key::UnknownRequest),
        }
    }

    pub(crate) fn security_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let data = &self.data;
        let glass = self.glass();
        let theme = self.theme;
        let close = div()
            .id("security-close")
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::ui_tokens::RADIUS_CTRL))
            .cursor_pointer()
            .hover(move |s| s.bg(glass.hover_overlay(theme)))
            .child(
                ely_gpui_component::primitives::Icon::new(
                    ely_gpui_component::primitives::IconName::X,
                )
                .size(ely_gpui_component::theme::IconSize::Sm)
                .color(rgb(theme.text_secondary)),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.security_open = false;
                cx.notify();
            }))
            .into_any_element();
        let mut body = div().flex().flex_col().gap_2();
        let mut count = 0;
        let mut approvals = self
            .sheet_card()
            .child(self.tr(crate::i18n::Key::PendingApprovals));
        for item in pending(&data.access) {
            let target = text(item, "approval_id").to_owned();
            let label = format!(
                "{} → {}",
                text(item, "origin_terminal_id"),
                text(item, "terminal_id")
            );
            approvals = approvals
                .child(div().child(self.scope_label(item)))
                .child(label)
                .child(self.sheet_button(
                    format!("review-{target}"),
                    self.tr(crate::i18n::Key::Review),
                    cx,
                    move |this, _| {
                        this.approval = Some(target.clone());
                    },
                ));
            count += 1;
        }
        if count == 0 {
            approvals = approvals.child(self.tr(crate::i18n::Key::NoPendingRequests))
        }
        body = body.child(approvals);
        let mut trusts = self
            .sheet_card()
            .child(self.tr(crate::i18n::Key::TrustedTerminals));
        let mut any = false;
        for trust in data.access["trusts"].as_array().into_iter().flatten() {
            any = true;
            let id = text(trust, "id").to_owned();
            trusts = trusts.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(text(trust, "origin_terminal_id").to_owned()),
                    )
                    .child(self.sheet_button(
                        format!("revoke-{id}"),
                        self.tr(crate::i18n::Key::Revoke),
                        cx,
                        move |this, _| {
                            this.send
                                .send(Command::Action(Action::AccessRevoke { target: id.clone() }));
                        },
                    )),
            );
        }
        trusts = if any {
            trusts.child(self.sheet_button(
                "revoke-all",
                self.tr(crate::i18n::Key::RevokeAllTrust),
                cx,
                |this, _| {
                    this.send.send(Command::Action(Action::AccessRevoke {
                        target: "@all".into(),
                    }));
                },
            ))
        } else {
            trusts.child(self.tr(crate::i18n::Key::NoTrustedSessions))
        };
        body = body.child(trusts);
        let mut locks = self
            .sheet_card()
            .child(self.tr(crate::i18n::Key::HumanControl));
        let mut locked = false;
        for (target, entry) in data.metadata.as_object().into_iter().flatten() {
            if entry["control"]["human_override_locked"] != true {
                continue;
            }
            locked = true;
            let id = target.clone();
            let label = crate::workspace::format_lock_label(target, entry);
            locks = locks.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(self.sheet_button(
                        format!("handback-{id}"),
                        self.tr(crate::i18n::Key::HandBack),
                        cx,
                        move |this, _| {
                            this.send.send(Command::Action(Action::AccessHandback {
                                target: id.clone(),
                            }));
                        },
                    )),
            );
        }
        if !locked {
            locks = locks.child(self.tr(crate::i18n::Key::NoManualLocks))
        }
        body = body.child(locks);
        if data.status["drain"] == "wait" {
            let remaining = data.status["active"].as_u64().unwrap_or_default();
            body = body.child(
                self.sheet_card()
                    .child(format!(
                        "{} · {remaining}",
                        self.tr(crate::i18n::Key::WaitingForTerminalsToExit)
                    ))
                    .child(self.sheet_button(
                        "stop-cancel",
                        self.tr(crate::i18n::Key::CancelWait),
                        cx,
                        |this, _| {
                            this.send.send(Command::Action(Action::StopCancel));
                        },
                    ))
                    .child(self.sheet_button(
                        "stop-terminate",
                        self.tr(crate::i18n::Key::TerminateAllWorkAndStop),
                        cx,
                        |this, _| {
                            this.send.send(Command::Action(Action::StopTerminate));
                        },
                    )),
            );
        } else if data.status["provider_mode"] == "service" && data.status["state"] == "ready" {
            body = body.child(self.sheet_card().child(self.sheet_button(
                "stop-wait",
                self.tr(crate::i18n::Key::StopServiceWhenWorkEnds),
                cx,
                |this, _| {
                    this.send.send(Command::Action(Action::StopWait));
                },
            )));
        }
        self.sheet(
            "security-list",
            self.tr(crate::i18n::Key::Security),
            close,
            body,
        )
    }

    pub(crate) fn approval_modal(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let close = self.sheet_button(
            "review-later",
            self.tr(crate::i18n::Key::ReviewLater),
            cx,
            |this, _| this.approval = None,
        );
        let title = self.tr(crate::i18n::Key::CrossTerminalRequest);
        let Some(row) = pending(&self.data.access)
            .find(|r| Some(text(r, "approval_id")) == self.approval.as_deref())
        else {
            return self.sheet(
                "expired-approval",
                title,
                close,
                self.sheet_card()
                    .child(self.tr(crate::i18n::Key::RequestExpired)),
            );
        };
        let mut card = self
            .sheet_card()
            .child(div().text_lg().child(self.scope_label(row)));
        for (key, label) in [
            ("origin_terminal_id", self.tr(crate::i18n::Key::Source)),
            ("terminal_id", self.tr(crate::i18n::Key::Target)),
            ("command_id", self.tr(crate::i18n::Key::Command)),
            ("approval_id", self.tr(crate::i18n::Key::Request)),
        ] {
            if let Some(value) = row[key].as_str() {
                card = card.child(format!("{label} · {value}"));
            }
        }
        let id = text(row, "approval_id").to_owned();
        let mut actions = div().flex().flex_wrap().gap_2();
        for (mode, label) in [
            ("deny", self.tr(crate::i18n::Key::Deny)),
            ("once", self.tr(crate::i18n::Key::OnlyThisTime)),
            (
                "session",
                self.tr(crate::i18n::Key::TrustSourceTerminalThisSession),
            ),
        ] {
            if mode == "once" && !allow_once(row) {
                continue;
            }
            let id = id.clone();
            actions = actions.child(self.sheet_button(
                format!("{mode}-{id}"),
                label,
                cx,
                move |this, _| {
                    if this.approval.as_ref() != Some(&id) {
                        return;
                    }
                    let target = id.clone();
                    let action = if mode == "deny" {
                        Action::AccessDeny { target }
                    } else {
                        Action::AccessApprove {
                            target,
                            mode: mode.into(),
                        }
                    };
                    this.send.send(Command::Action(action));
                    this.approval = None;
                },
            ));
        }
        card = card
            .child(
                div()
                    .text_color(rgb(self.theme.state_blocked))
                    .child(self.tr(crate::i18n::Key::TrustPermitsWorkspaceAccessUntil)),
            )
            .child(actions);
        self.sheet("approval-review", title, close, card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn one_time_access_is_only_for_a_bound_read() {
        for scope in ["send", "run", "kill", "unknown"] {
            assert!(!allow_once(&json!({"scope":scope,"command_id":"r_1"})));
        }
        for scope in ["output_snapshot", "command_stream"] {
            assert!(!allow_once(&json!({"scope":scope})));
            assert!(allow_once(&json!({"scope":scope,"command_id":"r_1"})));
        }
    }
}
