use super::*;
use crate::{
    terminal_canvas::terminal_canvas,
    theme::{MotionTokens, PaneHeaderMode},
    workspace::{TermMenu, panes, terminal},
};
use ely_gpui_component::primitives::IconName;
use loom_core::{Axis, Pane, SplitLayout};
use std::time::Duration;

fn should_show_header(mode: PaneHeaderMode, is_multi: bool) -> bool {
    matches!(mode, PaneHeaderMode::Always) || (mode == PaneHeaderMode::Auto && is_multi)
}

fn should_show_floating_pill(mode: PaneHeaderMode, is_multi: bool) -> bool {
    matches!(mode, PaneHeaderMode::FloatingPill) || (mode == PaneHeaderMode::Auto && !is_multi)
}

impl WorkspaceView {
    pub(crate) fn launch_here(&self, split: Option<(String, Axis)>, shell_id: Option<&str>) {
        let cwd = self.resolve_start_dir(split.is_some());
        let argv = self.resolve_shell_argv(shell_id);
        let expected_layout_rev = self.data.workspace.layout_rev;
        let action = match split {
            None => Action::New {
                argv,
                cwd,
                background: false,
                expected_layout_rev,
            },
            Some((target, axis)) => Action::PaneSplit {
                target,
                axis,
                argv,
                cwd,
                expected_layout_rev,
            },
        };
        self.send.send(Command::Action(action));
    }

    pub(super) fn work_area(
        &self,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let area = div().h_full().min_w_0().flex_1().flex().overflow_hidden();
        if let Some(tab) = self.data.workspace.tabs.iter().find(|t| t.id == self.tab) {
            let list = panes(tab);
            let is_multi = list.len() > 1 && self.shell.zoom.is_none();
            if let Some(id) = &self.shell.zoom
                && let Some(p) = list.into_iter().find(|p| p.id == *id)
            {
                return area.child(self.leaf(p, false, window, cx));
            }
            return area.child(self.split_tree(&tab.layout, vertical, is_multi, window, cx));
        }
        let glass = self.glass();
        let mut empty = area
            .rounded(px(12.))
            .border_1()
            .border_color(glass.border_subtle(self.theme))
            .bg(glass.bg_terminal(self.theme))
            .items_center()
            .justify_center()
            .flex_col()
            .gap_3();
        if self.data.status["state"] == "ready" {
            empty = empty.child(self.sheet_button(
                "first-terminal",
                self.tr(crate::i18n::Key::NewTerminalLabel),
                cx,
                |v, _| v.launch_here(None, None),
            ));
        }
        empty
    }

    fn split_tree(
        &self,
        tree: &SplitLayout,
        vertical: bool,
        is_multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tree {
            SplitLayout::Leaf(p) => self.leaf(p, is_multi, window, cx),
            SplitLayout::Split {
                axis,
                first,
                second,
            } => div()
                .min_w_0()
                .min_h_0()
                .flex_1()
                .flex()
                .overflow_hidden()
                .gap(px(6.))
                .when(vertical || *axis == Axis::Vertical, |e| e.flex_col())
                .child(self.split_tree(first, vertical, is_multi, window, cx))
                .child(self.split_tree(second, vertical, is_multi, window, cx))
                .into_any_element(),
        }
    }

    fn leaf(
        &self,
        p: &Pane,
        is_multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &p.id;
        let target = terminal(p);
        let active = self.pane == *id;
        let colors = self.theme;
        let glass = self.glass();
        let mode = self.prefs.effective_pane_header_mode();
        let show_hdr = should_show_header(mode, is_multi);
        let show_pill = should_show_floating_pill(mode, is_multi);
        let select = id.clone();
        let menu_target = target.clone();
        let mut leaf = div()
            .id(format!("pane-{id}"))
            .group("pane-card")
            .relative()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(if active && is_multi {
                rgb(colors.accent_primary)
            } else {
                glass.border_subtle(colors)
            })
            .bg(glass.bg_terminal(colors))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, window, cx| {
                    if !v.blocked() {
                        v.dismiss_popups();
                        window.focus(&v.focus, cx);
                        v.select(v.tab.clone(), select.clone(), cx);
                        if let Some(frame) = v.active_frame()
                            && !frame.control
                        {
                            v.send.send(Command::TakeControl(frame.target.clone()));
                        }
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, window, cx| {
                    if v.blocked() {
                        return;
                    }
                    if v.prefs.right_click_quick_action && !e.modifiers.shift {
                        if v.has_active_selection() {
                            v.copy_active_selection(cx);
                            v.clear_selection(cx);
                        } else if let Some(item) = cx.read_from_clipboard() {
                            gpui::EntityInputHandler::paste(v, item, window, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    v.dismiss_popups();
                    v.term_menu = Some(TermMenu {
                        target: menu_target.clone(),
                        x: f32::from(e.position.x),
                        y: f32::from(e.position.y),
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        if show_hdr {
            leaf = leaf.child(self.pane_title(p, active, cx));
        }
        let content = div().flex_1().min_h_0().w_full().overflow_hidden();
        if let Some(frame) = self.data.frames.get(target) {
            let search = self.data.search.get(target).cloned();
            let hovering_link = self
                .ime
                .hovered_url
                .as_ref()
                .is_some_and(|(t, ..)| t == target);
            leaf = leaf.child(content.child(terminal_canvas(
                frame.clone(),
                colors,
                glass,
                active,
                hovering_link,
                self.prefs.font_family.clone(),
                self.prefs.font_size,
                self.prefs.line_height,
                self.effective_cursor_kind(),
                search,
                self.send.clone(),
                window,
                cx,
            )));
        } else {
            let label = if self.data.metadata[target]["running"] == true {
                self.tr(crate::i18n::Key::OpeningView)
            } else {
                self.tr(crate::i18n::Key::TerminalEnded)
            };
            leaf = leaf.child(
                content
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(colors.text_secondary))
                    .child(label),
            );
        }
        if show_pill && !self.find.open {
            leaf = leaf.child(self.floating_pane_pill(p, is_multi, cx));
        }
        if self.find.open && active {
            leaf = leaf.child(self.find_bar_overlay(cx));
        }
        if active
            && !self.prefs.reduced_motion
            && window.is_window_active()
            && window.is_visible()
            && is_multi
            && let Some(start) = self.shell.flash
        {
            let duration = Duration::from_millis(MotionTokens::STANDARD.normal_ms.into());
            let phase = start.elapsed().as_secs_f32() / duration.as_secs_f32();
            if phase < 1. {
                window.request_animation_frame();
                leaf = leaf.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(11.))
                        .border_2()
                        .border_color(rgb(colors.accent_primary))
                        .opacity(0.65 * (1. - phase).powi(2)),
                );
            }
        }
        leaf.into_any_element()
    }

    fn floating_pane_pill(&self, p: &Pane, is_multi: bool, cx: &Context<Self>) -> Div {
        let id = &p.id;
        let t = self.theme;
        let glass = self.glass();
        let split_id = id.clone();
        let close_id = id.clone();
        let layout_rev = self.data.workspace.layout_rev;
        let running = self.data.metadata[terminal(p)]["running"] == true;
        div()
            .absolute()
            .top(px(8.))
            .right(px(12.))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .py(px(3.))
            .rounded(px(crate::ui_tokens::RADIUS_CTRL))
            .border_1()
            .border_color(glass.border_strong(t))
            .bg(glass.bg_popover(t))
            .shadow_sm()
            .opacity(0.0)
            .group_hover("pane-card", |s| s.opacity(0.95))
            .child(
                self.tool(
                    format!("fp-split-{id}"),
                    IconName::Columns2,
                    self.tr(crate::i18n::Key::SplitRight),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, _| {
                    v.launch_here(Some((split_id.clone(), Axis::Horizontal)), None);
                })),
            )
            .child(
                self.tool(
                    format!("fp-find-{id}"),
                    IconName::Search,
                    self.tr(crate::i18n::Key::Find),
                    self.find.open,
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    v.open_find_bar(window, cx);
                })),
            )
            .when(is_multi, |d| {
                d.child(
                    self.tool(
                        format!("fp-close-{id}"),
                        IconName::X,
                        self.tr(crate::i18n::Key::ClosePane),
                        false,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if running {
                            v.shell.confirm_pane(close_id.clone(), layout_rev);
                            cx.notify();
                        } else {
                            v.send.send(Command::Action(Action::PaneClose {
                                target: close_id.clone(),
                                terminate: false,
                                expected_layout_rev: layout_rev,
                            }));
                        }
                    })),
                )
            })
    }

    fn pane_title(&self, p: &Pane, active: bool, cx: &Context<Self>) -> Div {
        let id = &p.id;
        let t = self.theme;
        let glass = self.glass();
        let meta = &self.data.metadata[terminal(p)];
        let name = meta["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(terminal(p));
        let mut bar = div()
            .flex_none()
            .w_full()
            .h(px(28.))
            .flex()
            .items_center()
            .gap_1p5()
            .px_2p5()
            .border_b_1()
            .border_color(glass.border_subtle(t))
            .bg(glass.hover_overlay(t))
            .text_size(px(11.))
            .child(div().size(px(6.)).rounded_full().bg(rgb(if active {
                t.accent_primary
            } else {
                t.text_secondary
            })))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(if active {
                        t.text_primary
                    } else {
                        t.text_secondary
                    }))
                    .child(name.to_owned()),
            );
        for (axis, icon, label) in [
            (
                Axis::Horizontal,
                IconName::Columns2,
                self.tr(crate::i18n::Key::SplitRight),
            ),
            (
                Axis::Vertical,
                IconName::Rows2,
                self.tr(crate::i18n::Key::SplitBelow),
            ),
        ] {
            let key = id.clone();
            bar = bar.child(
                self.tool(format!("split-{axis:?}-{id}"), icon, label, false)
                    .on_click(cx.listener(move |v, _, _, _| {
                        v.launch_here(Some((key.clone(), axis)), None)
                    })),
            );
        }
        let zoom = self.shell.zoom.as_ref() == Some(id);
        let enlarge = id.clone();
        let detach = id.clone();
        let close = id.clone();
        let expected_layout_rev = self.data.workspace.layout_rev;
        let running = meta["running"] == true;
        bar.child(
            self.tool(
                format!("find-{id}"),
                IconName::Search,
                self.tr(crate::i18n::Key::Find),
                self.find.open && active,
            )
            .on_click(cx.listener(|v, _, window, cx| v.open_find_bar(window, cx))),
        )
        .child(
            self.tool(
                format!("zoom-{id}"),
                if zoom {
                    IconName::Minimize2
                } else {
                    IconName::Maximize2
                },
                self.tr(crate::i18n::Key::ZoomOrRestorePane),
                zoom,
            )
            .on_click(cx.listener(move |v, _, _, cx| {
                v.shell.zoom = (!zoom).then(|| enlarge.clone());
                cx.notify();
            })),
        )
        .child(
            self.tool(
                format!("detach-{id}"),
                IconName::ExternalLink,
                self.tr(crate::i18n::Key::DetachPane),
                false,
            )
            .on_click(cx.listener(move |v, _, _, _| {
                v.send.send(Command::Action(Action::PaneDetach {
                    target: detach.clone(),
                    expected_layout_rev,
                }));
            })),
        )
        .child(
            self.tool(
                format!("close-{id}"),
                IconName::X,
                self.tr(crate::i18n::Key::ClosePane),
                false,
            )
            .on_click(cx.listener(move |v, _, _, cx| {
                if running {
                    v.shell.confirm = Some(Confirm::Pane {
                        target: close.clone(),
                        revision: expected_layout_rev,
                    });
                    cx.notify();
                } else {
                    v.send.send(Command::Action(Action::PaneClose {
                        target: close.clone(),
                        terminate: false,
                        expected_layout_rev,
                    }));
                }
            })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_header_modes_match_spec() {
        assert!(!should_show_header(PaneHeaderMode::Auto, false));
        assert!(should_show_floating_pill(PaneHeaderMode::Auto, false));
        assert!(should_show_header(PaneHeaderMode::Auto, true));
        assert!(!should_show_floating_pill(PaneHeaderMode::Auto, true));
        assert!(should_show_header(PaneHeaderMode::Always, false));
        assert!(!should_show_header(PaneHeaderMode::FloatingPill, true));
        assert!(should_show_floating_pill(
            PaneHeaderMode::FloatingPill,
            true
        ));
        assert!(!should_show_header(PaneHeaderMode::Off, true));
        assert!(!should_show_floating_pill(PaneHeaderMode::Off, true));
    }
}
