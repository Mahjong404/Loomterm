//! One representative per tab with compact selectable Agent status styles
//! (no bulky monogram icon, no right-side pills), optional branch tag,
//! floating-capsule active styling, and frosted context menu.
mod filter_menu;
pub(crate) use filter_menu::FilterMenuState;

use crate::{
    Command, WorkspaceView,
    agent_status::{self, fact_color},
    theme::AgentStatusStyle,
    ui_tokens::{
        POPOVER_MS, RADIUS_BADGE, RADIUS_CTRL, TEXT_MD, TEXT_SM, apply_floating_capsule,
        clamp_popup_pos, menu_item, popover_surface, spring_soft,
    },
    workspace::{SidebarGroupMode, SidebarSortMode, TabMenu, panes, terminal},
};
use ely_gpui_component::{
    primitives::{Icon, IconName, Tooltip},
    theme::IconSize,
};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, rgb,
};
use loom_core::{
    AgentFact, AgentFilter, AgentStateRecord, Association, Axis, LogicalRepository, RepositoryGroup,
};
use loom_protocol::Action;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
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

fn is_internal_terminal_id(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("t_") else {
        return false;
    };
    rest.len() >= 8 && rest.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Resolves a user-facing sidebar title without ever exposing raw `t_...` IDs.
/// Priority: non-internal `title` -> last segment of `cwd` (keeping `C:\` / `/`) -> `None` (skeleton).
pub(crate) fn resolve_display_title(
    title: Option<&str>,
    cwd: Option<&str>,
    target: &str,
) -> Option<String> {
    if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty())
        && t != target
        && !is_internal_terminal_id(t)
    {
        return Some(t.to_owned());
    }
    let raw = cwd.map(str::trim).filter(|c| !c.is_empty())?;
    let trimmed = raw.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Some("/".into());
    }
    // Preserve Windows drive roots such as `C:` -> `C:\`.
    if trimmed.len() == 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        return Some(format!("{trimmed}\\"));
    }
    let last = trimmed
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or(trimmed);
    (!last.is_empty() && last != target && !is_internal_terminal_id(last)).then(|| last.to_owned())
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

// First boundary at which the compact label changes, including week/month rollover.
fn next_label_ms(age: u64) -> u64 {
    let (step, limit) = match age / 1000 {
        0..60 => (1, 60),
        60..3600 => (60, 3600),
        3600..86400 => (3600, 86400),
        86400..604800 => (86400, 604800),
        604800..2592000 => (604800, 2592000),
        2592000..31536000 => (2592000, 31536000),
        _ => (31536000, u64::MAX),
    };
    (age / 1000 / step + 1)
        .saturating_mul(step)
        .min(limit)
        .saturating_mul(1000)
}

#[test]
fn age_deadlines_use_label_boundaries() {
    assert_eq!(next_label_ms(4999), 5000);
    assert_eq!(next_label_ms(60000), 120000);
    assert_eq!(next_label_ms(29 * 86400000), 30 * 86400000);
    assert_eq!(next_label_ms(364 * 86400000), 365 * 86400000);
}

fn format_age(now_ms: u64, updated_at_ms: u64) -> String {
    let secs = now_ms.saturating_sub(updated_at_ms) / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        86400..604800 => format!("{}d", secs / 86400),
        604800..2592000 => format!("{}w", secs / 604800),
        2592000..31536000 => format!("{}mo", secs / 2592000),
        _ => format!("{}y", secs / 31536000),
    }
}

#[test]
fn ages_use_the_provider_clock_and_roll_over() {
    for (secs, expected) in [
        (0, "0s"),
        (59, "59s"),
        (60, "1m"),
        (3600, "1h"),
        (86399, "23h"),
        (86400, "1d"),
        (604800, "1w"),
        (2592000, "1mo"),
        (31536000, "1y"),
    ] {
        assert_eq!(format_age(701 + secs * 1000, 701), expected);
    }
    assert_eq!(format_age(1, 2), "0s");
}

type SidebarRowEntry = (String, u64, u8, AnyElement);

impl WorkspaceView {
    fn group_name(&self, group: &RepositoryGroup) -> String {
        let association = match group {
            RepositoryGroup::Unknown => return self.tr(crate::i18n::Key::Unknown).into(),
            RepositoryGroup::Current(a) | RepositoryGroup::Stale(a) => a,
        };
        match association {
            Association::Unassociated => self.tr(crate::i18n::Key::NoRepositoryLabel).into(),
            Association::Mixed => self.tr(crate::i18n::Key::MultipleRepositories).into(),
            Association::Single(repo) => repo_name(repo),
        }
    }

    fn tab_row(
        &mut self,
        tab: String,
        pane: String,
        target: &str,
        record: Option<&AgentStateRecord>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let publication = record.map(AgentStateRecord::read_key);
        let metadata = &self.data.metadata[target];
        let folder = metadata["cwd"].as_str().unwrap_or("");
        let resolved_title =
            resolve_display_title(metadata["title"].as_str(), metadata["cwd"].as_str(), target);
        let menu_cwd = (!folder.is_empty()).then(|| folder.to_owned());
        let branch = metadata["branch"].as_str().filter(|b| !b.is_empty());
        let running = metadata["running"] == true;
        let [show_icon, show_title, show_path, show_status, show_unread] = self.prefs.fields;
        let theme = self.theme;
        let glass = self.glass();
        let active = self.tab == tab;
        let style = self.prefs.agent_status_style;
        let is_rail = style == AgentStatusStyle::StatusRail;
        let fact = record.map_or(AgentFact::Idle, |r| r.fact);
        let sub_text = if show_status {
            record
                .and_then(|r| r.reason.as_deref())
                .filter(|s| !s.is_empty())
                .unwrap_or(folder)
        } else {
            folder
        };
        let age = record
            .filter(|_| show_status)
            .zip(self.data.agent_now_ms)
            .map(|(r, now)| {
                let at = Instant::now();
                let elapsed = self.data.agent_sample.map_or(0, |sample| {
                    at.saturating_duration_since(sample).as_millis() as u64
                });
                let ms = now.saturating_add(elapsed).saturating_sub(r.updated_at);
                let deadline = at
                    + Duration::from_millis(next_label_ms(ms).saturating_sub(ms).clamp(1, 60_000));
                self.next_age_tick = Some(self.next_age_tick.map_or(deadline, |t| t.min(deadline)));
                ms
            });
        let tint_time = matches!(fact, AgentFact::Blocked | AgentFact::Error)
            || (is_rail && fact == AgentFact::Done);
        let time_color = if tint_time {
            fact_color(fact, theme)
        } else {
            theme.text_secondary
        };

        let indicator = show_icon.then(|| {
            let state = self
                .agent_since
                .entry(tab.clone())
                .or_insert_with(|| agent_status::Transition::new(fact));
            state.set(fact);
            state.render(style, theme, self.animating, self.started)
        });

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
                        let text_opt = if show_title {
                            resolved_title.clone()
                        } else {
                            resolve_display_title(None, metadata["cwd"].as_str(), target)
                        };
                        match text_opt {
                            Some(label) => d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(TEXT_MD))
                                    .font_weight(if active {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .child(label),
                            ),
                            None => {
                                // Subtle skeleton bar until shell reports OSC title or CWD.
                                let skel_bg = if theme.is_dark {
                                    gpui::rgba(0xFFFFFF18)
                                } else {
                                    gpui::rgba(0x181C2618)
                                };
                                let pulse = if self.animating {
                                    let ph = (self.started.elapsed().as_secs_f32() / 1.2)
                                        * std::f32::consts::TAU;
                                    0.45 + 0.35 * (0.5 + 0.5 * ph.sin())
                                } else {
                                    0.6
                                };
                                d.child(
                                    div()
                                        .w(px(96.))
                                        .h(px(12.))
                                        .rounded(px(4.))
                                        .bg(skel_bg)
                                        .opacity(pulse),
                                )
                            }
                        }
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
            );

        let mut text = div()
            .flex()
            .min_w_0()
            .flex_1()
            .flex_col()
            .gap(px(2.))
            .child(title_line);
        if show_path && !self.prefs.single_line {
            let sub_color = if show_status && matches!(fact, AgentFact::Blocked | AgentFact::Error)
            {
                fact_color(fact, theme)
            } else {
                theme.text_secondary
            };
            text = text.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(sub_color))
                    .child(sub_text.to_owned()),
            );
        }

        let close_tab_id = tab.clone();
        let menu_tab_id = tab.clone();
        let menu_pane_id = pane.clone();
        // Normal flex trailing slot keeps long titles/CWDs truncating cleanly before `×`.
        let trailing_slot = div()
            .relative()
            .flex_none()
            .min_w(px(22.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_end()
            .when_some(age, |d, ms| {
                let txt = format_age(ms, 0);
                let mut label = div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(px(TEXT_SM))
                    .font_weight(if tint_time {
                        gpui::FontWeight::MEDIUM
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_color(rgb(time_color))
                    .group_hover("tab-row", |s| s.opacity(0.0))
                    .relative();
                let phase = ms % 1000;
                if self.animating
                    && phase < 180
                    && ms >= 1000
                    && next_label_ms(ms - phase - 1) == ms - phase
                {
                    let p = phase as f32 / 180.;
                    let mix = p * p * (3. - 2. * p);
                    label = label
                        .child(
                            div()
                                .absolute()
                                .right_0()
                                .opacity(1. - mix)
                                .child(format_age(ms - 1000, 0)),
                        )
                        .child(div().opacity(mix).child(txt))
                        .child(
                            gpui::canvas(
                                |_, _, _| (),
                                |_, _, window, _| window.request_animation_frame(),
                            )
                            .absolute()
                            .inset_0(),
                        );
                } else {
                    label = label.child(txt);
                }
                d.child(label)
            })
            .child(
                div()
                    .id(format!("tab-close-{tab}"))
                    .absolute()
                    .right_0()
                    .size(px(20.))
                    .rounded(px(RADIUS_BADGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.0)
                    .group_hover("tab-row", |s| s.opacity(0.88))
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
            );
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
            .gap(px(6.))
            .when(!active, |s| {
                s.hover(move |h| h.bg(glass.hover_overlay(theme)))
            })
            .children(indicator)
            .child(text)
            .child(trailing_slot)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.dismiss_popups();
                    this.tab_menu = Some(TabMenu {
                        tab_id: menu_tab_id.clone(),
                        pane_id: menu_pane_id.clone(),
                        cwd: menu_cwd.clone(),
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
        let filter_active = self.filter != AgentFilter::All
            || self.group_mode != SidebarGroupMode::Repo
            || self.sort_mode != SidebarSortMode::Recent;
        let attention = self.attention_count();
        let shell_ent = cx.entity();
        let prev_shell_bounds = self.shell.shell_btn_bounds;
        let shell_measure = gpui::canvas(
            move |bounds, _, cx| {
                let changed = prev_shell_bounds.is_none_or(|p| {
                    (f32::from(p.origin.x) - f32::from(bounds.origin.x)).abs() > 0.5
                        || (f32::from(p.origin.y) - f32::from(bounds.origin.y)).abs() > 0.5
                        || (f32::from(p.size.width) - f32::from(bounds.size.width)).abs() > 0.5
                        || (f32::from(p.size.height) - f32::from(bounds.size.height)).abs() > 0.5
                });
                if changed {
                    shell_ent.update(cx, |v, _| v.shell.shell_btn_bounds = Some(bounds));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let filter_ent = cx.entity();
        let prev_filter_bounds = self.shell.filter_btn_bounds;
        let filter_measure = gpui::canvas(
            move |bounds, _, cx| {
                let changed = prev_filter_bounds.is_none_or(|p| {
                    (f32::from(p.origin.x) - f32::from(bounds.origin.x)).abs() > 0.5
                        || (f32::from(p.origin.y) - f32::from(bounds.origin.y)).abs() > 0.5
                        || (f32::from(p.size.width) - f32::from(bounds.size.width)).abs() > 0.5
                        || (f32::from(p.size.height) - f32::from(bounds.size.height)).abs() > 0.5
                });
                if changed {
                    filter_ent.update(cx, |v, _| v.shell.filter_btn_bounds = Some(bounds));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .px_2()
            .pt_2()
            .pb_1p5()
            // Pure-icon SplitButton (+ | ⌄) moved from top title bar.
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .rounded(px(RADIUS_CTRL))
                    .border_1()
                    .border_color(glass.border_subtle(theme))
                    .bg(glass.hover_overlay(theme))
                    .child(shell_measure)
                    .child(
                        div()
                            .id("new-tab")
                            .h_full()
                            .w(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded_l(px(RADIUS_CTRL))
                            .tooltip(Tooltip::text(self.tr(crate::i18n::Key::NewTerminalLabel)))
                            .hover(move |s| s.bg(glass.hover_overlay(theme)))
                            .child(
                                Icon::new(IconName::Plus)
                                    .size(IconSize::Sm)
                                    .color(rgb(theme.text_primary)),
                            )
                            .on_click(cx.listener(|view, _, _, _| view.launch_here(None, None))),
                    )
                    .child(div().w(px(1.)).h(px(16.)).bg(glass.border_subtle(theme)))
                    .child(
                        div()
                            .id("shell-picker")
                            .h_full()
                            .w(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded_r(px(RADIUS_CTRL))
                            .when(self.shell_menu_open, |s| s.bg(glass.selected_fill(theme)))
                            .hover(move |s| s.bg(glass.hover_overlay(theme)))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::Xs)
                                    .color(rgb(theme.text_secondary)),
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
            // Single Antigravity-style icon button for Group By / Sort By / Filters.
            .child(
                div()
                    .id("filter-more")
                    .relative()
                    .cursor_pointer()
                    .rounded(px(RADIUS_CTRL))
                    .size(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(Tooltip::text(self.tr(crate::i18n::Key::Filters)))
                    .when(filter_active || self.filter_menu.open, |d| {
                        d.bg(glass.selected_fill(theme))
                    })
                    .hover(move |d| d.bg(glass.hover_overlay(theme)))
                    .child(filter_measure)
                    .child(Icon::new(IconName::Filter).size(IconSize::Sm).color(rgb(
                        if filter_active {
                            theme.accent_primary
                        } else {
                            theme.text_secondary
                        },
                    )))
                    .when(attention > 0 && !filter_active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(5.))
                                .right(px(5.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(rgb(theme.state_blocked)),
                        )
                    })
                    .on_click(cx.listener(|v, _, _, cx| {
                        let open = !v.filter_menu.open;
                        v.dismiss_popups();
                        if open {
                            v.filter_menu.open_now();
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
    }

    pub(crate) fn tab_context_menu(
        &self,
        menu: TabMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let mac = cfg!(target_os = "macos");
        let p_right = menu.pane_id.clone();
        let p_down = menu.pane_id.clone();
        let t_detach = menu.tab_id.clone();
        let t_close = menu.tab_id.clone();
        let cwd_copy = menu.cwd.clone();
        let layout_rev = self.data.workspace.layout_rev;
        let vp = window.viewport_size();
        let max_h = (f32::from(vp.height) - 16.0).max(120.0);
        let (left_x, top_y) = clamp_popup_pos(
            menu.x,
            menu.y,
            210.,
            188.0_f32.min(max_h),
            f32::from(vp.width),
            f32::from(vp.height),
        );
        popover_surface(t, glass)
            .id("tab-context-menu")
            .absolute()
            .left(px(left_x))
            .top(px(top_y))
            .w(px(210.))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .p_1p5()
            .flex()
            .flex_col()
            .gap(px(2.))
            .occlude()
            .child(
                menu_item(
                    "tab-ctx-split-r",
                    t,
                    glass,
                    IconName::Columns2,
                    self.tr(crate::i18n::Key::SplitRight),
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.launch_here(Some((p_right.clone(), Axis::Horizontal)), None);
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "tab-ctx-split-d",
                    t,
                    glass,
                    IconName::Rows2,
                    self.tr(crate::i18n::Key::SplitBelow),
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.launch_here(Some((p_down.clone(), Axis::Vertical)), None);
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "tab-ctx-detach",
                    t,
                    glass,
                    IconName::ExternalLink,
                    self.tr(crate::i18n::Key::DetachTab),
                    None,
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
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .when_some(cwd_copy, |d, path| {
                d.child(
                    menu_item(
                        "tab-ctx-cwd",
                        t,
                        glass,
                        IconName::Copy,
                        self.tr(crate::i18n::Key::CopyCwd),
                        None,
                        false,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.dismiss_popups();
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                        cx.notify();
                    })),
                )
            })
            .child(
                menu_item(
                    "tab-ctx-close",
                    t,
                    glass,
                    IconName::X,
                    self.tr(crate::i18n::Key::CloseTab),
                    Some(if mac { "Cmd+W" } else { "Ctrl+W" }),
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
        self.next_age_tick = None;
        let mut grouped: Vec<(&RepositoryGroup, Vec<SidebarRowEntry>)> = Vec::new();
        let mut sessions = BTreeMap::<&str, Vec<&AgentStateRecord>>::new();
        for record in &data.agents {
            sessions
                .entry(&record.terminal_id)
                .or_default()
                .push(record);
        }
        let mut attached = BTreeSet::new();
        let mut flat_items: Vec<SidebarRowEntry> = Vec::new();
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
            let target_id = terminal(pane);
            let title_key = resolve_display_title(
                data.metadata[target_id]["title"].as_str(),
                data.metadata[target_id]["cwd"].as_str(),
                target_id,
            )
            .unwrap_or_default()
            .to_ascii_lowercase();
            let updated = representative.map_or(0, |r| r.updated_at);
            let prio = representative.map_or(5, |r| match r.fact {
                AgentFact::Blocked => 0,
                AgentFact::Error => 1,
                AgentFact::Done => 2,
                AgentFact::Working => 3,
                AgentFact::Idle | AgentFact::Unknown => 4,
            });
            let row = self.tab_row(
                tab.id.clone(),
                pane.id.clone(),
                target_id,
                representative,
                cx,
            );
            if self.group_mode == SidebarGroupMode::Flat {
                flat_items.push((title_key, updated, prio, row));
            } else {
                let group = data
                    .groups
                    .get(&tab.id)
                    .unwrap_or(&RepositoryGroup::Unknown);
                if let Some((_, rows)) = grouped.iter_mut().find(|(g, _)| *g == group) {
                    rows.push((title_key, updated, prio, row));
                } else {
                    grouped.push((group, vec![(title_key, updated, prio, row)]));
                }
            }
        }
        let sort_mode = self.sort_mode;
        // One timer for all displayed rows. Repainting a frame must not postpone it.
        if let Some(deadline) = self.next_age_tick {
            if self
                .age_timer
                .as_ref()
                .is_none_or(|(at, _)| *at > deadline + Duration::from_millis(2))
            {
                let task = cx.spawn(async move |view, cx| {
                    cx.background_executor()
                        .timer(deadline.saturating_duration_since(Instant::now()))
                        .await;
                    let _ = view.update(cx, |v, cx| {
                        v.age_timer = None;
                        cx.notify();
                    });
                });
                self.age_timer = Some((deadline, task));
            }
        } else {
            self.age_timer = None;
        }
        sort_sidebar_items(&mut flat_items, sort_mode);
        for (_, rows) in &mut grouped {
            sort_sidebar_items(rows, sort_mode);
        }
        let theme = self.theme;
        let ui_fs = self.prefs.ui_font_size;
        let heading = |name: String| {
            div()
                .truncate()
                .px_2()
                .pt_2()
                .pb_1()
                .text_size(px((ui_fs - 2.0).max(11.0)))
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
        if self.group_mode == SidebarGroupMode::Flat {
            list = list.children(flat_items.into_iter().map(|(_, _, _, r)| r));
        } else {
            for (group, rows) in grouped {
                list = list
                    .child(heading(self.group_name(group)))
                    .children(rows.into_iter().map(|(_, _, _, r)| r));
            }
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
            let bg_title = resolve_display_title(meta["title"].as_str(), meta["cwd"].as_str(), id);
            let mut row = div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded(px(RADIUS_CTRL))
                .text_size(px(TEXT_MD))
                .child(
                    div().flex_1().min_w_0().truncate().child(match bg_title {
                        Some(label) => div().truncate().child(label).into_any_element(),
                        None => div()
                            .w(px(84.))
                            .h(px(11.))
                            .rounded(px(4.))
                            .bg(if self.theme.is_dark {
                                gpui::rgba(0xFFFFFF18)
                            } else {
                                gpui::rgba(0x181C2618)
                            })
                            .into_any_element(),
                    }),
                );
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
            .text_size(px(ui_fs))
            .text_color(rgb(theme.text_primary))
            .child(self.filters(cx))
            .child(list)
            .into_any_element()
    }
}

fn sort_sidebar_items<T>(items: &mut [(String, u64, u8, T)], sort_mode: SidebarSortMode) {
    items.sort_by(|a, b| match sort_mode {
        SidebarSortMode::Recent => b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)),
        SidebarSortMode::Name => a.0.cmp(&b.0),
        SidebarSortMode::Priority => a.2.cmp(&b.2).then_with(|| b.1.cmp(&a.1)),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_display_title_never_exposes_internal_ids() {
        let id = "t_01a2c6a7-8b9c-7def-8012-3456789abcde";
        assert_eq!(
            resolve_display_title(Some("PowerShell"), Some("C:\\Users\\Alice"), id).as_deref(),
            Some("PowerShell")
        );
        assert_eq!(
            resolve_display_title(Some(""), Some("C:\\Users\\Surtr Muelsyse"), id).as_deref(),
            Some("Surtr Muelsyse")
        );
        assert_eq!(
            resolve_display_title(Some(id), Some("/home/dev/proj/"), id).as_deref(),
            Some("proj")
        );
        assert_eq!(
            resolve_display_title(None, Some("C:\\"), id).as_deref(),
            Some("C:\\")
        );
        assert_eq!(
            resolve_display_title(None, Some("/"), id).as_deref(),
            Some("/")
        );
        assert_eq!(resolve_display_title(Some(id), None, id), None);
        assert_eq!(resolve_display_title(None, None, id), None);
    }

    #[test]
    fn sort_sidebar_items_orders_by_mode_deterministically() {
        let mut items = vec![
            ("beta".to_owned(), 10u64, 3u8, 1),
            ("alpha".to_owned(), 5u64, 0u8, 2),
            ("gamma".to_owned(), 20u64, 2u8, 3),
        ];
        sort_sidebar_items(&mut items, SidebarSortMode::Name);
        assert_eq!(items.iter().map(|i| i.3).collect::<Vec<_>>(), vec![2, 1, 3]);
        sort_sidebar_items(&mut items, SidebarSortMode::Recent);
        assert_eq!(items.iter().map(|i| i.3).collect::<Vec<_>>(), vec![3, 1, 2]);
        sort_sidebar_items(&mut items, SidebarSortMode::Priority);
        assert_eq!(items.iter().map(|i| i.3).collect::<Vec<_>>(), vec![2, 3, 1]);
    }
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
