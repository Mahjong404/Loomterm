//! One representative per tab with compact selectable Agent status styles
//! (no bulky monogram icon, no right-side pills), optional branch tag,
//! floating-capsule active styling, and frosted context menu.
use crate::{
    Command, WorkspaceView,
    agent_status::{self, fact_color},
    theme::AgentStatusStyle,
    ui_tokens::{
        POPOVER_MS, RADIUS_BADGE, RADIUS_CTRL, TEXT_BASE, TEXT_MD, TEXT_SM, apply_floating_capsule,
        popover_surface, spring_soft,
    },
    workspace::{TabMenu, panes, terminal},
};
use ely_gpui_component::{
    primitives::{Icon, IconName},
    theme::IconSize,
};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, px, rgb,
};
use loom_core::{
    AgentFact, AgentFilter, AgentStateRecord, Association, Axis, LogicalRepository, RepositoryGroup,
};
use loom_protocol::Action;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

fn identity(r: &AgentStateRecord) -> (&str, &str) {
    (&r.terminal_id, &r.session_id)
}

fn tab_focus<'a>(
    focused: &'a BTreeMap<String, loom_core::ReadKey>,
    tab: &str,
) -> Option<(&'a str, &'a str)> {
    focused
        .get(tab)
        .map(|key| (key.terminal_id.as_str(), key.session_id.as_str()))
}

fn repo_name(repo: &LogicalRepository) -> String {
    match repo {
        LogicalRepository::Remote { authority, path } => {
            format!("{authority}/{}", path.trim_start_matches('/'))
        }
        LogicalRepository::Local {
            canonical_git_common_dir: path,
            ..
        } => {
            let dir = if path.ends_with(".git") {
                path.parent().unwrap_or(path)
            } else {
                path
            };
            dir.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| dir.to_string_lossy().into_owned())
        }
    }
}

fn format_age(updated_at_ms: i64) -> String {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let secs = (now_ms - updated_at_ms).max(0) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format!("{}h", secs / 3600)
    }
}

impl WorkspaceView {
    fn group_name(&self, group: &RepositoryGroup) -> String {
        let association = match group {
            RepositoryGroup::Unknown => return self.tr(crate::i18n::Key::Unknown).into(),
            RepositoryGroup::Current(a) | RepositoryGroup::Stale(a) => a,
        };
        let label = match association {
            Association::Unassociated => self.tr(crate::i18n::Key::NoRepositoryLabel).into(),
            Association::Mixed => self.tr(crate::i18n::Key::MultipleRepositories).into(),
            Association::Single(repo) => repo_name(repo),
        };
        if matches!(group, RepositoryGroup::Stale(_)) {
            format!("{} · {label}", self.tr(crate::i18n::Key::Stale))
        } else {
            label
        }
    }

    fn tab_row(
        &self,
        tab: String,
        pane: String,
        target: &str,
        record: Option<&AgentStateRecord>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let publication = record.map(AgentStateRecord::read_key);
        let metadata = &self.data.metadata[target];
        let title = metadata["title"]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or(target);
        let folder = metadata["cwd"].as_str().unwrap_or("");
        let branch = metadata["branch"].as_str().filter(|b| !b.is_empty());
        let running = metadata["running"] == true;
        let [show_icon, show_title, show_path, _, show_unread] = self.prefs.fields;
        let theme = self.theme;
        let glass = self.glass();
        let active = self.tab == tab;
        let style = self.prefs.agent_status_style;
        let is_rail = style == AgentStatusStyle::StatusRail;
        let fact = record.map_or(AgentFact::Idle, |r| r.fact);
        let sub_text = record
            .and_then(|r| r.reason.as_deref())
            .filter(|s| !s.is_empty())
            .unwrap_or(folder);
        let age = record.map(|r| format_age(r.updated_at as i64));
        let tint_time = matches!(fact, AgentFact::Blocked | AgentFact::Error)
            || (is_rail && fact == AgentFact::Done);
        let time_color = if tint_time {
            fact_color(fact, theme)
        } else {
            theme.text_secondary
        };

        let left_indicator = show_icon
            .then(|| agent_status::indicator(style, record, theme, self.animating, self.started))
            .flatten();
        let left_rail = (show_icon && is_rail)
            .then(|| agent_status::status_rail(record, theme, self.animating, self.started))
            .flatten();

        let title_line = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .flex_1()
                    .when(
                        show_unread && record.is_some_and(AgentStateRecord::unread),
                        |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .size(px(5.))
                                    .rounded_full()
                                    .bg(rgb(theme.accent_primary)),
                            )
                        },
                    )
                    .when(show_title || (!show_path && !show_icon), |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_MD))
                                .font_weight(if active {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::NORMAL
                                })
                                .child(if show_title {
                                    title.to_owned()
                                } else {
                                    target.to_owned()
                                }),
                        )
                    })
                    .when_some(
                        branch.filter(|_| self.prefs.show_branch_tag && !self.prefs.single_line),
                        |d, br| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px(px(4.))
                                    .py(px(1.))
                                    .rounded(px(RADIUS_BADGE - 1.))
                                    .bg(glass.hover_overlay(theme))
                                    .text_size(px(TEXT_SM - 1.))
                                    .text_color(rgb(theme.text_secondary))
                                    .child(br.to_owned()),
                            )
                        },
                    ),
            )
            .when_some(age, |d, txt| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SM))
                        .font_weight(if tint_time {
                            gpui::FontWeight::MEDIUM
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(rgb(time_color))
                        .group_hover("tab-row", |s| s.opacity(0.0))
                        .child(txt),
                )
            });

        let mut text = div()
            .flex()
            .min_w_0()
            .flex_1()
            .flex_col()
            .gap(px(2.))
            .child(title_line);
        if show_path && !self.prefs.single_line {
            let sub_color = if matches!(fact, AgentFact::Blocked | AgentFact::Error) {
                fact_color(fact, theme)
            } else {
                theme.text_secondary
            };
            text = text.child(
                div()
                    .truncate()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(sub_color))
                    .child(sub_text.to_owned()),
            );
        }

        let close_tab_id = tab.clone();
        let menu_tab_id = tab.clone();
        let menu_pane_id = pane.clone();
        let row = apply_floating_capsule(div(), theme, glass, active)
            .id(format!("tab-{tab}"))
            .group("tab-row")
            .relative()
            .overflow_hidden()
            .flex()
            .w_full()
            .items_center()
            .cursor_pointer()
            .h(px(if self.prefs.single_line { 34. } else { 48. }))
            .when(is_rail, |d| d.pl(px(12.)).pr_2())
            .when(!is_rail, |d| d.px_2p5())
            .gap(px(8.))
            .when(!active, |s| {
                s.hover(move |h| h.bg(glass.hover_overlay(theme)))
            })
            .children(left_rail)
            .children(left_indicator)
            .child(text)
            .child(
                div()
                    .id(format!("tab-close-{tab}"))
                    .absolute()
                    .right(px(6.))
                    .size(px(20.))
                    .rounded(px(RADIUS_BADGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.0)
                    .group_hover("tab-row", |s| s.opacity(0.85))
                    .hover(move |s| s.bg(glass.hover_overlay(theme)).opacity(1.0))
                    .child(
                        Icon::new(IconName::X)
                            .size(IconSize::Xs)
                            .color(rgb(theme.text_secondary)),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_tab(close_tab_id.clone(), cx);
                        cx.stop_propagation();
                    })),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.dismiss_popups();
                    this.tab_menu = Some(TabMenu {
                        tab_id: menu_tab_id.clone(),
                        pane_id: menu_pane_id.clone(),
                        running,
                        x: f32::from(e.position.x),
                        y: f32::from(e.position.y),
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select(tab.clone(), pane.clone(), cx);
                this.publication = publication.clone();
                window.focus(&this.focus, cx);
            }));
        row.into_any_element()
    }

    fn attention_count(&self) -> usize {
        self.data
            .agents
            .iter()
            .filter(|r| {
                r.fact == AgentFact::Blocked
                    || (r.unread() && matches!(r.fact, AgentFact::Done | AgentFact::Error))
            })
            .count()
    }

    fn filters(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let glass = self.glass();
        let attention = self.attention_count();
        let more_active = matches!(
            self.filter,
            AgentFilter::Waiting | AgentFilter::Failed | AgentFilter::UnreadDone
        );
        let more_label = match self.filter {
            AgentFilter::Waiting => self.tr(crate::i18n::Key::BlockedLabel),
            AgentFilter::Failed => self.tr(crate::i18n::Key::Error),
            AgentFilter::UnreadDone => self.tr(crate::i18n::Key::UnreadDone),
            _ => self.tr(crate::i18n::Key::StateMenu),
        };
        let pill =
            |id: &'static str, filter: AgentFilter, label: &'static str, count: Option<usize>| {
                let active = self.filter == filter;
                div()
                    .id(id)
                    .cursor_pointer()
                    .rounded(px(RADIUS_BADGE))
                    .px_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(TEXT_SM))
                    .when(active, |d| {
                        d.bg(glass.selected_fill(theme))
                            .text_color(rgb(theme.accent_primary))
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!active, |d| d.text_color(rgb(theme.text_secondary)))
                    .hover(move |d| d.bg(glass.hover_overlay(theme)))
                    .child(label)
                    .when_some(count.filter(|&c| c > 0), |d, c| {
                        d.child(
                            div()
                                .px(px(5.))
                                .rounded_full()
                                .bg(glass.selected_fill(theme))
                                .text_size(px(TEXT_SM - 1.))
                                .text_color(rgb(theme.accent_primary))
                                .child(c.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.dismiss_popups();
                        v.filter = filter;
                        cx.notify();
                    }))
            };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px_2()
            .pt_2()
            .pb_1p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(pill(
                        "filter-all",
                        AgentFilter::All,
                        self.tr(crate::i18n::Key::All),
                        None,
                    ))
                    .child(pill(
                        "filter-attention",
                        AgentFilter::Attention,
                        self.tr(crate::i18n::Key::Attention),
                        Some(attention),
                    )),
            )
            .child(
                div()
                    .id("filter-more")
                    .cursor_pointer()
                    .rounded(px(RADIUS_BADGE))
                    .px_1p5()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .text_size(px(TEXT_SM))
                    .when(more_active, |d| {
                        d.bg(glass.selected_fill(theme))
                            .text_color(rgb(theme.accent_primary))
                    })
                    .when(!more_active, |d| d.text_color(rgb(theme.text_secondary)))
                    .hover(move |d| d.bg(glass.hover_overlay(theme)))
                    .child(more_label)
                    .child(Icon::new(IconName::ChevronDown).size(IconSize::Xs))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let open = !v.filter_menu_open;
                        v.dismiss_popups();
                        v.filter_menu_open = open;
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
    }

    pub(crate) fn filter_dropdown(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let mut menu = popover_surface(t, glass)
            .id("filter-dropdown")
            .absolute()
            .left(px(120.))
            .top(px(76.))
            .w(px(148.))
            .p_1()
            .flex()
            .flex_col()
            .gap(px(2.))
            .occlude();
        for (filter, label) in [
            (
                AgentFilter::Waiting,
                self.tr(crate::i18n::Key::BlockedLabel),
            ),
            (AgentFilter::Failed, self.tr(crate::i18n::Key::Error)),
            (
                AgentFilter::UnreadDone,
                self.tr(crate::i18n::Key::UnreadDone),
            ),
        ] {
            let active = self.filter == filter;
            menu = menu.child(
                div()
                    .id(format!("filter-opt-{filter:?}"))
                    .px_2()
                    .py_1p5()
                    .rounded(px(RADIUS_BADGE))
                    .cursor_pointer()
                    .text_size(px(TEXT_MD))
                    .when(active, |d| {
                        d.bg(glass.selected_fill(t))
                            .text_color(rgb(t.accent_primary))
                    })
                    .hover(move |d| d.bg(glass.hover_overlay(t)))
                    .child(label)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.filter = filter;
                        v.dismiss_popups();
                        cx.notify();
                    })),
            );
        }
        menu.with_animation(
            "filter-dd-enter",
            Animation::new(Duration::from_millis(POPOVER_MS)),
            |d, prog| {
                let s = spring_soft(prog);
                d.opacity(prog.clamp(0.0, 1.0)).top(px(76. - 6. * (1. - s)))
            },
        )
        .into_any_element()
    }

    pub(crate) fn tab_context_menu(&self, menu: TabMenu, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let row = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .px_2p5()
                .py_1p5()
                .rounded(px(RADIUS_BADGE))
                .cursor_pointer()
                .text_size(px(TEXT_MD))
                .text_color(rgb(if danger {
                    t.state_error
                } else {
                    t.text_primary
                }))
                .hover(move |s| s.bg(glass.hover_overlay(t)))
                .child(label)
        };
        let p_right = menu.pane_id.clone();
        let p_down = menu.pane_id.clone();
        let t_detach = menu.tab_id.clone();
        let t_close = menu.tab_id.clone();
        let layout_rev = self.data.workspace.layout_rev;
        let top_y = menu.y.min(680.);
        popover_surface(t, glass)
            .id("tab-context-menu")
            .absolute()
            .left(px(menu.x.min(1100.)))
            .top(px(top_y))
            .w(px(176.))
            .p_1p5()
            .flex()
            .flex_col()
            .gap(px(2.))
            .occlude()
            .child(
                row(
                    "tab-ctx-split-r",
                    self.tr(crate::i18n::Key::SplitRight),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.launch_here(Some((p_right.clone(), Axis::Horizontal)), None);
                    cx.notify();
                })),
            )
            .child(
                row(
                    "tab-ctx-split-d",
                    self.tr(crate::i18n::Key::SplitBelow),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.launch_here(Some((p_down.clone(), Axis::Vertical)), None);
                    cx.notify();
                })),
            )
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .child(
                row(
                    "tab-ctx-detach",
                    self.tr(crate::i18n::Key::DetachTab),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.send.send(Command::Action(Action::TabDetach {
                        target: t_detach.clone(),
                        expected_layout_rev: layout_rev,
                    }));
                    cx.notify();
                })),
            )
            .child(
                row(
                    "tab-ctx-close",
                    self.tr(crate::i18n::Key::CloseTab),
                    menu.running,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.close_tab(t_close.clone(), cx);
                })),
            )
            .with_animation(
                "tab-ctx-enter",
                Animation::new(Duration::from_millis(POPOVER_MS)),
                move |d, prog| {
                    let s = spring_soft(prog);
                    d.opacity(prog.clamp(0.0, 1.0))
                        .top(px(top_y - 6. * (1. - s)))
                },
            )
            .into_any_element()
    }

    pub(crate) fn sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let data = self.data.clone();
        let mut grouped: Vec<(&RepositoryGroup, Vec<AnyElement>)> = Vec::new();
        let mut sessions = BTreeMap::<&str, Vec<&AgentStateRecord>>::new();
        for record in &data.agents {
            sessions
                .entry(&record.terminal_id)
                .or_default()
                .push(record);
        }
        let mut attached = BTreeSet::new();
        for tab in &data.workspace.tabs {
            let leaves = panes(tab);
            attached.extend(leaves.iter().map(|p| terminal(p).as_str()));
            let candidates = leaves
                .iter()
                .filter_map(|p| sessions.get(terminal(p).as_str()))
                .flatten()
                .copied();
            let previous = self
                .representatives
                .get(&tab.id)
                .map(|(t, s)| (t.as_str(), s.as_str()));
            let focused = tab_focus(&self.last_focus, &tab.id);
            let representative = self.filter.representative(candidates, previous, focused);
            if let Some(r) = representative {
                if previous != Some(identity(r)) {
                    self.representatives.insert(
                        tab.id.clone(),
                        (r.terminal_id.clone(), r.session_id.clone()),
                    );
                }
            } else if self.filter != AgentFilter::All {
                continue;
            }
            let Some(pane) = leaves
                .iter()
                .find(|p| representative.is_some_and(|r| r.terminal_id == *terminal(p)))
                .or_else(|| leaves.iter().find(|p| p.id == self.pane))
                .or_else(|| leaves.first())
            else {
                continue;
            };
            let row = self.tab_row(
                tab.id.clone(),
                pane.id.clone(),
                terminal(pane),
                representative,
                cx,
            );
            let group = data
                .groups
                .get(&tab.id)
                .unwrap_or(&RepositoryGroup::Unknown);
            if let Some((_, rows)) = grouped.iter_mut().find(|(g, _)| *g == group) {
                rows.push(row);
            } else {
                grouped.push((group, vec![row]));
            }
        }
        let theme = self.theme;
        let heading = |name: String| {
            div()
                .truncate()
                .px_2()
                .pt_2()
                .pb_1()
                .text_size(px(TEXT_SM))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(theme.text_secondary))
                .child(name)
        };
        let mut list = div()
            .id("repository-tabs")
            .flex_1()
            .min_h_0()
            .px_2()
            .pb_2()
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll();
        for (group, rows) in grouped {
            list = list.child(heading(self.group_name(group))).children(rows);
        }
        let mut first = true;
        for (id, meta) in data.metadata.as_object().into_iter().flatten() {
            if attached.contains(id.as_str()) || meta["running"] != true {
                continue;
            }
            let record = self.filter.representative(
                sessions.get(id.as_str()).into_iter().flatten().copied(),
                None,
                None,
            );
            if record.is_none() && self.filter != AgentFilter::All {
                continue;
            }
            if first {
                list = list.child(heading(self.tr(crate::i18n::Key::Background).into()));
                first = false;
            }
            let title = meta["title"]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(id);
            let mut row = div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded(px(RADIUS_CTRL))
                .text_size(px(TEXT_MD))
                .child(div().flex_1().min_w_0().truncate().child(title.to_owned()));
            let expected_layout_rev = data.workspace.layout_rev;
            let target = id.clone();
            row = row.child(self.sheet_button(
                format!("attach-tab-{id}"),
                self.tr(crate::i18n::Key::Tab),
                cx,
                move |view, _| {
                    view.send.send(Command::Action(Action::TabAttach {
                        target: target.clone(),
                        expected_layout_rev,
                    }));
                },
            ));
            if !self.pane.is_empty() {
                let target = self.pane.clone();
                let terminal_id = id.clone();
                row = row.child(self.sheet_button(
                    format!("attach-pane-{id}"),
                    self.tr(crate::i18n::Key::Pane),
                    cx,
                    move |view, _| {
                        view.send.send(Command::Action(Action::PaneAttach {
                            target: target.clone(),
                            terminal_id: terminal_id.clone(),
                            axis: Axis::Horizontal,
                            expected_layout_rev,
                        }));
                    },
                ));
            }
            list = list.child(row);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(TEXT_BASE))
            .text_color(rgb(theme.text_primary))
            .child(self.filters(cx))
            .child(list)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn working_representative_keeps_the_previous_tabs_focused_session() {
        let working = |id: &str| AgentStateRecord {
            terminal_id: id.into(),
            session_id: format!("session-{id}"),
            task_id: None,
            source_seq: None,
            fact: AgentFact::Working,
            reason: None,
            source: loom_core::StateSource::L1Emit,
            confidence: loom_core::Confidence::Authoritative,
            published_epoch: 1,
            updated_at: 1,
            unread_epoch: None,
        };
        let (a, b, c) = (working("a"), working("b"), working("c"));
        let focused = BTreeMap::from([
            ("first".into(), b.read_key()),
            ("second".into(), c.read_key()),
        ]);
        let choice = AgentFilter::All.representative([&a, &b], None, tab_focus(&focused, "first"));
        assert_eq!(choice, Some(&b));
    }
    #[test]
    fn grouping_labels_preserve_remote_namespaces() {
        let repo = LogicalRepository::Remote {
            authority: "host".into(),
            path: "org/app".into(),
        };
        assert_eq!(repo_name(&repo), "host/org/app");
    }
}
