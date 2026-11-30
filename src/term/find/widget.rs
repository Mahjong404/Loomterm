use ely_gpui_component::{
    buttons::{ButtonVariant, IconButton, ToggleButton, ToggleItem},
    editor::FindOptions,
    forms::Input,
    i18n::text,
    primitives::IconName,
    theme::{ActiveTheme, ControlSize, Elevation, Radius, TextSize},
};
use gpui::{App, Context, Div, InteractiveElement, ParentElement, SharedString, Styled, div};

use super::{Finder, TerminalView};
use crate::term::input::{FIND, FindNewer};

impl Finder {
    fn count(&self, cx: &App) -> SharedString {
        if let Some(error) = &self.error {
            return error.clone();
        }
        let total = self.found.hits.len();
        match (self.current, total) {
            (_, 0) => text(cx, "find.none", &[]),
            (Some(current), total) => text(
                cx,
                "find.at",
                &[
                    ("at", &(current + 1).to_string()),
                    ("total", &total.to_string()),
                ],
            ),
            (None, total) => text(cx, "find.found", &[("total", &total.to_string())]),
        }
    }
}

impl TerminalView {
    pub(in crate::term) fn find_box(&self, cx: &Context<Self>) -> Option<Div> {
        let finder = self.finder.as_ref()?;
        let theme = cx.theme();
        let colors = &theme.colors;
        let size = ControlSize::Sm;
        let label_width = theme.label_width();
        let options = finder.options;
        let found = !finder.found.hits.is_empty();
        let toggle = |key: &'static str, icon, on, set: fn(&mut FindOptions, bool)| {
            let view = cx.entity().downgrade();
            ToggleButton::new(
                (key, cx.entity_id()),
                ToggleItem::new(key).icon(icon).tooltip(text(cx, key, &[])),
                on,
            )
            .size(size)
            .on_toggle(move |on, _, cx| {
                let _ = view.update(cx, |view, cx| {
                    let Some(finder) = &view.finder else {
                        return;
                    };
                    let mut options = finder.options;
                    set(&mut options, on);
                    view.set_options(options, cx);
                });
            })
        };
        let icon_button = |key: &'static str, icon| {
            IconButton::new((key, cx.entity_id()), icon)
                .variant(ButtonVariant::Ghost)
                .size(size)
                .tooltip(text(cx, key, &[]))
        };
        let step = |key, icon, newer| {
            icon_button(key, icon)
                .disabled(!found)
                .on_click(cx.listener(move |view, _, _, cx| view.step(newer, cx)))
        };
        let close = icon_button("dialog.close", IconName::X)
            .on_click(cx.listener(|view, _, window, cx| view.close_find(window, cx)));

        // Let each group wrap as a unit once the query's preferred width no longer fits.
        let group = || {
            div()
                .flex()
                .flex_wrap()
                .flex_shrink_0()
                .max_w_full()
                .gap_1()
        };
        let mut count = div().max_w_full().flex_shrink_0().text_color(if found {
            colors.fg_muted
        } else {
            colors.danger
        });
        if finder.error.is_none() {
            count = count.truncate();
        }

        Some(
            div()
                .w(label_width * 2.75)
                .max_w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .p_1()
                .rounded(theme.radius(Radius::Md))
                .border_1()
                .border_color(colors.border)
                .bg(colors.overlay)
                .shadow(theme.elevation(Elevation::Floating))
                .text_size(theme.text_size(TextSize::Xs))
                .key_context(FIND)
                .on_action(cx.listener(|view, _: &FindNewer, _, cx| view.step(true, cx)))
                .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        view.close_find(window, cx);
                    }
                }))
                .child(
                    div()
                        .flex_1()
                        .flex_basis(label_width * 0.5)
                        .min_w_0()
                        .child(Input::new(&finder.query).size(size)),
                )
                .child(
                    group()
                        .child(toggle(
                            "find.case",
                            IconName::CaseSensitive,
                            options.case,
                            |next, on| next.case = on,
                        ))
                        .child(toggle(
                            "find.word",
                            IconName::WholeWord,
                            options.word,
                            |next, on| next.word = on,
                        ))
                        .child(toggle(
                            "find.regex",
                            IconName::Regex,
                            options.regex,
                            |next, on| next.regex = on,
                        )),
                )
                .child(count.child(finder.count(cx)))
                .child(
                    group()
                        .child(step("find.previous", IconName::ArrowUp, false))
                        .child(step("find.next", IconName::ArrowDown, true))
                        .child(close),
                ),
        )
    }
}
