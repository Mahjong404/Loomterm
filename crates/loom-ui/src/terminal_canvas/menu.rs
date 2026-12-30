//! Right-click context menu for the terminal canvas.
//! Uses ONLY the target snapshot captured when the menu opened (S1) and clamps
//! inside the viewport (F6).
use crate::{
    Command, TerminalInput, WorkspaceView,
    i18n::Key,
    ui_tokens::{POPOVER_MS, clamp_popup_pos, menu_item, popover_surface, spring_soft},
    workspace::TermMenu,
};
use ely_gpui_component::primitives::IconName;
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use loom_core::Axis;
use loom_protocol::Action;
use std::time::Duration;

impl WorkspaceView {
    pub(crate) fn terminal_context_menu(
        &self,
        menu: TermMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let mac = cfg!(target_os = "macos");
        let vp = window.viewport_size();
        let max_h = (f32::from(vp.height) - 16.0).max(120.0);
        let est_h = 340.0_f32.min(max_h);
        let (left, top) = clamp_popup_pos(
            menu.x,
            menu.y,
            224.0,
            est_h,
            f32::from(vp.width),
            f32::from(vp.height),
        );
        let tab_id = menu.tab_id;
        let pane_id = menu.pane_id;
        let target = menu.target;
        let layout_rev = menu.layout_rev;
        let running = menu.running;
        let title = menu.title;
        let cwd = menu.cwd;
        let is_zoomed = self.shell.zoom.as_ref() == Some(&pane_id);

        let (p_copy, t_copy) = (pane_id.clone(), target.clone());
        let (p_paste, t_paste) = (pane_id.clone(), target.clone());
        let (p_all, t_all) = (pane_id.clone(), target.clone());
        let (p_find, tab_find, t_find) = (pane_id.clone(), tab_id.clone(), target.clone());
        let (p_sr, t_sr) = (pane_id.clone(), target.clone());
        let (p_sd, t_sd) = (pane_id.clone(), target.clone());
        let (p_zoom, tab_zoom, t_zoom) = (pane_id.clone(), tab_id.clone(), target.clone());
        let is_zoomed_now = is_zoomed;
        let (p_det, t_det) = (pane_id.clone(), target.clone());
        let (p_clr, t_clr) = (pane_id.clone(), target.clone());
        let (p_cls, t_cls) = (pane_id.clone(), target.clone());
        let (cls_title, cls_cwd) = (title.clone(), cwd.clone());

        popover_surface(t, glass)
            .id("term-context-menu")
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(224.))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .p_1p5()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                menu_item(
                    "ctx-copy",
                    t,
                    glass,
                    IconName::Copy,
                    self.tr(Key::Copy),
                    Some(if mac { "Cmd+C" } else { "Ctrl+Shift+C" }),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_copy, &t_copy) {
                        v.copy_selection_for(&t_copy, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "ctx-paste",
                    t,
                    glass,
                    IconName::Clipboard,
                    self.tr(Key::Paste),
                    Some(if mac { "Cmd+V" } else { "Ctrl+V" }),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_paste, &t_paste)
                        && let Some(frame) = v.data.frames.get(&t_paste).filter(|f| f.control)
                        && let Some(clip) = cx.read_from_clipboard()
                        && let Some(text) = clip.text().filter(|s| !s.is_empty())
                    {
                        v.pasting_target = Some((
                            t_paste.clone(),
                            std::time::Instant::now() + Duration::from_millis(650),
                        ));
                        v.send.send(Command::Input(
                            t_paste.clone(),
                            TerminalInput::Paste {
                                revision: frame.grid.revision,
                                text,
                            },
                        ));
                    }
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "ctx-select-all",
                    t,
                    glass,
                    IconName::Square,
                    self.tr(Key::SelectAll),
                    Some(if mac { "Cmd+A" } else { "Ctrl+Shift+A" }),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_all, &t_all) {
                        v.select_all_for(&t_all, cx);
                    }
                })),
            )
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .child(
                menu_item(
                    "ctx-find",
                    t,
                    glass,
                    IconName::Search,
                    self.tr(Key::Find),
                    Some(if mac { "Cmd+F" } else { "Ctrl+Shift+F" }),
                    false,
                )
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_find, &t_find) {
                        v.select(tab_find.clone(), p_find.clone(), cx);
                        v.open_find_bar(window, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "ctx-split-r",
                    t,
                    glass,
                    IconName::Columns2,
                    self.tr(Key::SplitRight),
                    Some(if mac { "Cmd+D" } else { "Ctrl+Shift+E" }),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_sr, &t_sr) {
                        v.launch_here(Some((p_sr.clone(), Axis::Horizontal)), None);
                    }
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "ctx-split-d",
                    t,
                    glass,
                    IconName::Rows2,
                    self.tr(Key::SplitBelow),
                    Some(if mac { "Cmd+Shift+D" } else { "Ctrl+Shift+O" }),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_sd, &t_sd) {
                        v.launch_here(Some((p_sd.clone(), Axis::Vertical)), None);
                    }
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "ctx-zoom",
                    t,
                    glass,
                    if is_zoomed {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    },
                    if is_zoomed {
                        self.tr(Key::RestorePane)
                    } else {
                        self.tr(Key::ZoomPane)
                    },
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_zoom, &t_zoom) {
                        let animated = !v.prefs.reduced_motion
                            && !cx.reduce_motion()
                            && window.is_window_active();
                        if is_zoomed_now {
                            v.shell.start_zoom(None, animated);
                        } else {
                            v.select(tab_zoom.clone(), p_zoom.clone(), cx);
                            v.shell.start_zoom(Some(p_zoom.clone()), animated);
                        }
                    }
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "ctx-detach-pane",
                    t,
                    glass,
                    IconName::ExternalLink,
                    self.tr(Key::DetachPane),
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_det, &t_det) {
                        v.send.send(Command::Action(Action::PaneDetach {
                            target: p_det.clone(),
                            expected_layout_rev: layout_rev,
                        }));
                    }
                    cx.notify();
                })),
            )
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .child(
                menu_item(
                    "ctx-clear",
                    t,
                    glass,
                    IconName::Trash2,
                    self.tr(Key::ClearScreen),
                    Some(if mac { "Cmd+K" } else { "Ctrl+Shift+K" }),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if v.pane_matches(&p_clr, &t_clr) {
                        v.send.send(Command::Input(
                            t_clr.clone(),
                            TerminalInput::Key {
                                key: "l".into(),
                                modifiers: 1 << 2,
                            },
                        ));
                    }
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "ctx-close-pane",
                    t,
                    glass,
                    IconName::X,
                    self.tr(Key::ClosePane),
                    None,
                    running,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    if !v.pane_matches(&p_cls, &t_cls) {
                        return;
                    }
                    if running {
                        v.shell.confirm_pane_named(
                            p_cls.clone(),
                            layout_rev,
                            cls_title.clone(),
                            cls_cwd.clone(),
                        );
                    } else {
                        v.send.send(Command::Action(Action::PaneClose {
                            target: p_cls.clone(),
                            terminate: false,
                            expected_layout_rev: layout_rev,
                        }));
                    }
                    cx.notify();
                })),
            )
            .with_animation(
                "term-ctx-enter",
                Animation::new(Duration::from_millis(POPOVER_MS)),
                move |d, prog| {
                    let s = spring_soft(prog);
                    d.opacity(prog.clamp(0.0, 1.0)).top(px(top - 6. * (1. - s)))
                },
            )
            .into_any_element()
    }
}
