//! One representative per tab. Group identity is always the provider's
//! all-pane repository result, never the focused terminal's path.
use crate::{
    Command, WorkspaceView,
    workspace::{panes, terminal},
};
use gpui::{
    Animation, AnimationExt, AnyElement, BorderStyle, Context, Div, InteractiveElement,
    IntoElement, ParentElement, StatefulInteractiveElement, Styled, canvas, div, outline, point,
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
            dir.to_string_lossy().into_owned()
        }
    }
}

fn monogram(title: &str) -> String {
    title
        .split_whitespace()
        .next()
        .and_then(|s| s.chars().find(|c| c.is_alphanumeric()))
        .map_or_else(|| ">_".into(), |c| c.to_uppercase().collect())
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

    fn badge(&self, title: &str, record: Option<&AgentStateRecord>) -> (Div, Option<Div>) {
        use AgentFact::*;
        let theme = self.theme;
        let fact = record.map_or(Unknown, |r| r.fact);
        let (glyph, color, label) = match fact {
            Working => ("◌", theme.state_working, self.tr(crate::i18n::Key::Working)),
            Blocked => ("Ⅱ", theme.state_blocked, self.tr(crate::i18n::Key::Blocked)),
            Done => ("✓", theme.state_done, self.tr(crate::i18n::Key::Done)),
            Error => ("!", theme.state_error, self.tr(crate::i18n::Key::Error)),
            Idle => ("·", theme.text_secondary, self.tr(crate::i18n::Key::Idle)),
            Unknown => (
                "?",
                theme.text_secondary,
                self.tr(crate::i18n::Key::UnknownLabel),
            ),
        };
        let mut icon = div()
            .relative()
            .flex_none()
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(if fact == Working { 14. } else { 9. }))
            .bg(rgb(theme.bg_window))
            .text_color(rgb(theme.accent_primary))
            .text_size(px(17.))
            .child(monogram(title));
        if fact == Working {
            let start = self.started;
            let animate = self.animating;
            icon = icon.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        if !window.content_mask().bounds.intersects(&bounds) {
                            return;
                        }
                        window.paint_quad(
                            outline(bounds, rgb(color), BorderStyle::Solid).corner_radii(px(16.)),
                        );
                        let angle = if animate && !cx.reduce_motion() {
                            window.request_animation_frame();
                            start.elapsed().as_secs_f32() % 1.15 / 1.15 * std::f32::consts::TAU
                        } else {
                            0.
                        };
                        let at = bounds.center()
                            + point(px(15. * angle.cos() - 2.), px(15. * angle.sin() - 2.));
                        window.paint_quad(
                            gpui::fill(
                                gpui::Bounds::new(at, gpui::size(px(4.), px(4.))),
                                rgb(color),
                            )
                            .corner_radii(px(2.)),
                        );
                    },
                )
                .absolute()
                .left(px(-2.))
                .top(px(-2.))
                .size(px(32.)),
            );
        }
        if let Some(r) = record {
            let chip = div()
                .absolute()
                .bottom(px(-3.))
                .right(px(-4.))
                .size(px(15.))
                .rounded_full()
                .bg(rgb(color))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(rgb(theme.bg_surface))
                .child(glyph);
            icon = if self.animating {
                icon.child(chip.with_animation(
                    format!("fact-{}-{}", r.session_id, r.published_epoch),
                    Animation::new(Duration::from_millis(160)),
                    |d, t| d.bottom(px(-3. - 3. * (1. - t))).opacity(t),
                ))
            } else {
                icon.child(chip)
            };
        }
        let status = (record.is_some()
            && self.prefs.fields[3]
            && self.shell.show_state(self.prefs.single_line))
        .then(|| {
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(rgb(color))
                .child(label)
        });
        (icon, status)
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
        let [show_icon, show_title, show_path, _, show_unread] = self.prefs.fields;
        let (icon, status) = self.badge(title, record);
        let theme = self.theme;
        let mut text = div()
            .flex()
            .min_w_0()
            .flex_1()
            .gap_1()
            .when(!self.prefs.single_line, |d| d.flex_col());
        if show_title || (!show_path && !show_icon) {
            text = text.child(div().truncate().child(if show_title {
                title.to_owned()
            } else {
                target.to_owned()
            }));
        }
        if show_path {
            text = text.child(
                div()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(theme.text_secondary))
                    .child(folder.to_owned()),
            );
        }
        div()
            .id(format!("tab-{tab}"))
            .flex()
            .w_full()
            .items_center()
            .cursor_pointer()
            .h(px(if self.prefs.single_line { 40. } else { 54. }))
            .px_1()
            .gap(px(6.))
            .rounded(px(8.))
            .when(self.tab == tab, |s| s.bg(rgb(theme.accent_selected)))
            .hover(move |s| s.bg(rgb(theme.border_subtle)))
            .child(div().flex_none().size(px(5.)).rounded_full().when(
                show_unread && record.is_some_and(AgentStateRecord::unread),
                |d| d.bg(rgb(theme.accent_primary)),
            ))
            .when(show_icon, |d| d.child(icon))
            .child(text)
            .children(status)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select(tab.clone(), pane.clone(), cx);
                this.publication = publication.clone();
                window.focus(&this.focus, cx);
            }))
            .into_any_element()
    }

    fn filters(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_1()
            .text_size(px(11.));
        for (filter, label) in [
            (AgentFilter::All, self.tr(crate::i18n::Key::All)),
            (AgentFilter::Attention, self.tr(crate::i18n::Key::Attention)),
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
            let theme = self.theme;
            bar = bar.child(
                div()
                    .id(format!("filter-{filter:?}"))
                    .cursor_pointer()
                    .rounded(px(6.))
                    .px_1()
                    .py_1()
                    .child(label)
                    .when(self.filter == filter, |d| {
                        d.bg(rgb(theme.accent_selected))
                            .text_color(rgb(theme.accent_primary))
                    })
                    .hover(move |d| d.bg(rgb(theme.border_subtle)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.filter = filter;
                        cx.notify();
                    })),
            );
        }
        bar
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
                .py_1()
                .text_size(px(11.))
                .text_color(rgb(theme.text_secondary))
                .child(name)
        };
        let mut list = div()
            .id("repository-tabs")
            .flex_1()
            .min_h_0()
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
                .py_1()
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
        let label = if self.shell.sidebar_width() < 240. {
            self.tr(crate::i18n::Key::New)
        } else {
            self.tr(crate::i18n::Key::NewTerminal)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .p_1()
            .text_size(px(13.))
            .text_color(rgb(theme.text_primary))
            .child(self.sheet_button("new-sidebar", label, cx, |view, _| view.launch_here(None)))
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
        assert_eq!(monogram(" 演示"), "演");
    }
}
