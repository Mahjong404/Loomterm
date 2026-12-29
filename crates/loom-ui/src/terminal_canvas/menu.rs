//! Right-click context menu for the terminal canvas.
use crate::{
    Command, TerminalInput, WorkspaceView,
    i18n::Key,
    ui_tokens::{POPOVER_MS, RADIUS_BADGE, TEXT_MD, TEXT_SM, popover_surface, spring_soft},
    workspace::TermMenu,
};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px, rgb,
};
use loom_core::Axis;
use std::time::Duration;

impl WorkspaceView {
    pub(crate) fn terminal_context_menu(
        &self,
        menu: TermMenu,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let mac = cfg!(target_os = "macos");
        let item = |id: &'static str, label: &'static str, hint: &'static str| {
            div()
                .id(id)
                .px_2p5()
                .py_1p5()
                .rounded(px(RADIUS_BADGE))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .text_size(px(TEXT_MD))
                .hover(move |s| s.bg(glass.hover_overlay(t)))
                .child(label)
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(t.text_secondary))
                        .child(hint),
                )
        };
        let target = menu.target;
        let top = menu.y.min(620.);
        popover_surface(t, glass)
            .id("term-context-menu")
            .occlude()
            .absolute()
            .left(px(menu.x.min(1150.)))
            .top(px(top))
            .w(px(210.))
            .p_1p5()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                item(
                    "ctx-copy",
                    self.tr(Key::Copy),
                    if mac { "Cmd+C" } else { "Ctrl+Shift+C" },
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.dismiss_popups();
                    v.copy_active_selection(cx);
                    cx.notify();
                })),
            )
            .child(
                item(
                    "ctx-paste",
                    self.tr(Key::Paste),
                    if mac { "Cmd+V" } else { "Ctrl+V" },
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    v.dismiss_popups();
                    if let Some(clip) = cx.read_from_clipboard() {
                        gpui::EntityInputHandler::paste(v, clip, window, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                item(
                    "ctx-select-all",
                    self.tr(Key::SelectAll),
                    if mac { "Cmd+A" } else { "Ctrl+Shift+A" },
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.dismiss_popups();
                    v.select_all_visible(cx);
                })),
            )
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .child(
                item(
                    "ctx-find",
                    self.tr(Key::Find),
                    if mac { "Cmd+F" } else { "Ctrl+Shift+F" },
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    v.dismiss_popups();
                    v.open_find_bar(window, cx);
                })),
            )
            .child(
                item(
                    "ctx-split-r",
                    self.tr(Key::SplitRight),
                    if mac { "Cmd+D" } else { "Ctrl+Shift+E" },
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.dismiss_popups();
                    if !v.pane.is_empty() {
                        v.launch_here(Some((v.pane.clone(), Axis::Horizontal)), None);
                    }
                    cx.notify();
                })),
            )
            .child(
                item(
                    "ctx-split-d",
                    self.tr(Key::SplitBelow),
                    if mac { "Cmd+Shift+D" } else { "Ctrl+Shift+O" },
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.dismiss_popups();
                    if !v.pane.is_empty() {
                        v.launch_here(Some((v.pane.clone(), Axis::Vertical)), None);
                    }
                    cx.notify();
                })),
            )
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .child(
                item(
                    "ctx-clear",
                    self.tr(Key::ClearScreen),
                    if mac { "Cmd+K" } else { "Ctrl+Shift+K" },
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.send.send(Command::Input(
                        target.clone(),
                        TerminalInput::Key {
                            key: "l".into(),
                            modifiers: 1 << 2,
                        },
                    ));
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
