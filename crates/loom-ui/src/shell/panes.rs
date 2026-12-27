use super::*;
use crate::{
    terminal_canvas::terminal_canvas,
    theme::MotionTokens,
    workspace::{panes, terminal},
};
use ely_gpui_component::primitives::IconName;
use gpui::canvas;
use loom_core::{Axis, Pane, SplitLayout};
use std::{cell::Cell, rc::Rc, time::Duration};

fn title_visible(previous: bool, y: f32) -> bool {
    y >= 0. && y <= if previous { 52. } else { 26. }
}

impl WorkspaceView {
    pub(crate) fn launch_here(&self, split: Option<(String, Axis)>) {
        // OSC metadata is display data. Only a user-selected local directory
        // should ever become a process's initial working directory.
        let Ok(cwd) = std::env::current_dir() else {
            return;
        };
        let expected_layout_rev = self.data.workspace.layout_rev;
        let argv = Vec::new();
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
        let area = div()
            .h_full()
            .min_w_0()
            .flex_1()
            .flex()
            .p(px(5.))
            .rounded(px(11.))
            .overflow_hidden()
            .bg(rgb(self.theme.bg_surface));
        if let Some(tab) = self.data.workspace.tabs.iter().find(|t| t.id == self.tab) {
            if let Some(id) = &self.shell.zoom
                && let Some(p) = panes(tab).into_iter().find(|p| p.id == *id)
            {
                return area.child(self.leaf(p, window, cx));
            }
            return area.child(self.split_tree(&tab.layout, vertical, window, cx));
        }
        let mut empty = area.items_center().justify_center().flex_col().gap_3();
        if self.data.status["state"] == "ready" {
            empty = empty.child(self.sheet_button(
                "first-terminal",
                self.tr(crate::i18n::Key::NewTerminalLabel),
                cx,
                |v, _| v.launch_here(None),
            ));
        }
        empty
    }

    fn split_tree(
        &self,
        tree: &SplitLayout,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tree {
            SplitLayout::Leaf(p) => self.leaf(p, window, cx),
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
                .gap(px(4.))
                .when(vertical || *axis == Axis::Vertical, |e| e.flex_col())
                .child(self.split_tree(first, vertical, window, cx))
                .child(self.split_tree(second, vertical, window, cx))
                .into_any_element(),
        }
    }

    fn leaf(&self, p: &Pane, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = &p.id;
        let target = terminal(p);
        let active = self.pane == *id;
        let hovered = self.shell.hover.as_ref() == Some(id);
        let colors = self.theme;
        let key = id.clone();
        let select = id.clone();
        let top = Rc::new(Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let anchor = top.clone();
        let mut leaf = div()
            .relative()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(if active {
                colors.border_active
            } else {
                colors.border_subtle
            }))
            .bg(rgb(colors.bg_terminal))
            .child(
                canvas(move |bounds, _, _| anchor.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .id(format!("pane-{id}"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, window, cx| {
                    if !v.blocked() {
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
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                if v.prefs.pinned || v.shell.drag.is_some() || v.blocked() {
                    return;
                }
                let shown = v.shell.hover.as_ref() == Some(&key);
                if title_visible(shown, f32::from(e.position.y - top.get().origin.y)) != shown {
                    v.shell.hover = (!shown).then(|| key.clone());
                    cx.notify();
                }
            }));
        if hovered {
            // GPUI hover callbacks can go false during a press. Keep the
            // buttons alive through mouse-up while the pointer is in the pane.
            let id = id.clone();
            let view = cx.weak_entity();
            let leave = move |cx: &mut gpui::App| {
                let _ = view.update(cx, |v, cx| {
                    if v.shell.hover.as_ref() == Some(&id) {
                        v.shell.hover = None;
                        cx.notify();
                    }
                });
            };
            leaf = leaf.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let exit = leave.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Bubble && !bounds.contains(&e.position)
                            {
                                leave(cx);
                            }
                        });
                        window.on_mouse_event(move |_: &gpui::MouseExitEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Bubble {
                                exit(cx);
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        if self.prefs.pinned {
            leaf = leaf.child(self.pane_title(p, cx));
        }
        let content = div().flex_1().min_h_0().w_full().overflow_hidden();
        if let Some(frame) = self.data.frames.get(target) {
            leaf = leaf.child(content.child(terminal_canvas(
                frame.clone(),
                colors,
                active,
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
            leaf = leaf.child(content.flex().items_center().justify_center().child(label));
        }
        if hovered && !self.prefs.pinned {
            leaf = leaf.child(self.pane_title(p, cx).absolute().top_0().left_0());
        }
        if active
            && !self.prefs.reduced_motion
            && window.is_window_active()
            && window.is_visible()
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
                        .rounded(px(6.))
                        .border_2()
                        .border_color(rgb(colors.accent_primary))
                        .opacity(0.86 * (1. - phase).powi(2)),
                );
            }
        }
        leaf.into_any_element()
    }

    fn pane_title(&self, p: &Pane, cx: &Context<Self>) -> Div {
        let id = &p.id;
        let meta = &self.data.metadata[terminal(p)];
        let name = meta["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(terminal(p));
        let mut bar = div()
            .flex_none()
            .w_full()
            .h(px(34.))
            .flex()
            .items_center()
            .px_1()
            .bg(rgb(self.theme.bg_surface))
            .child(div().flex_1().min_w_0().truncate().child(name.to_owned()));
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
                    .on_click(
                        cx.listener(move |v, _, _, _| v.launch_here(Some((key.clone(), axis)))),
                    ),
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

#[test]
fn title_hysteresis_has_distinct_enter_and_leave_bands() {
    assert!(title_visible(false, 26.));
    assert!(!title_visible(false, 27.));
    assert!(title_visible(true, 52.));
    assert!(!title_visible(true, 53.));
}
