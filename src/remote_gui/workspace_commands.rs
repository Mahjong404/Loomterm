use ely_gpui_component::{
    buttons::{Button, ButtonVariant, IconButton},
    i18n::text,
    navigation::{Command as Row, CommandPalette},
    primitives::IconName,
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    App, Context, Div, Entity, Focusable, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowHandle, div, relative,
};

use super::{RemoteTerminal, RemoteWorkspace};
use crate::{
    keymap::{self, Command},
    settings::{SettingsStore, window::SettingsWindow},
    term::input::FIND_INPUT,
};

impl RemoteWorkspace {
    fn command_terminal(&self) -> Option<Entity<RemoteTerminal>> {
        Some(self.panes.get(&self.active()?.focused)?.view.clone())
    }

    pub(super) fn commands_button(&self, cx: &mut Context<Self>) -> IconButton {
        IconButton::new("commands", IconName::Keyboard)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .tooltip(text(cx, "et.session.commands", &[]))
            .on_click(cx.listener(|this, _, _, cx| {
                this.commands_open = this.command_terminal().is_some();
                cx.notify();
            }))
    }

    pub(super) fn pinned_commands(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        let pinned = &SettingsStore::get(cx).pinned;
        if pinned.is_empty() {
            return None;
        }
        let available = self.command_terminal().is_some();
        let this = cx.entity();
        let buttons: Vec<_> = keymap::commands()
            .into_iter()
            .filter(|command| command.pinnable() && pinned.contains(&command.name))
            .map(|command| {
                let this = this.clone();
                Button::new(
                    SharedString::from(format!("pinned-{}", command.name)),
                    command.title(cx),
                )
                .size(ControlSize::Sm)
                .variant(ButtonVariant::Ghost)
                .disabled(!available)
                .on_click(move |_, window, cx| {
                    if let Some(terminal) = this.read(cx).command_terminal() {
                        run(&command, &terminal, window, cx);
                    }
                })
            })
            .collect();
        (!buttons.is_empty()).then(|| {
            div()
                .id("pinned")
                .flex_shrink_0()
                .max_h(relative(0.5))
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .gap_1()
                .p_2()
                .border_t_1()
                .border_color(cx.theme().colors.border)
                .children(buttons)
        })
    }

    pub(super) fn commands_palette(&self, cx: &mut Context<Self>) -> Option<CommandPalette> {
        if !self.commands_open {
            return None;
        }
        let terminal = self.command_terminal()?;
        let finding = terminal.read(cx).query.is_some();
        let settings = settings_window(cx).is_some();
        let shortcuts = &SettingsStore::get(cx).shortcuts;
        let all = keymap::commands();
        let (closer, this) = (cx.entity(), cx.entity());
        let mut palette = CommandPalette::new("commands", move |_, cx| {
            closer.update(cx, |this, cx| {
                this.commands_open = false;
                cx.notify();
            });
        });
        for group in all.chunk_by(|a, b| a.group == b.group) {
            let rows = group
                .iter()
                .filter(|command| match command.context() {
                    Some(FIND_INPUT) => finding,
                    Some(crate::settings::window::CONTEXT) => settings,
                    _ => true,
                })
                .map(|command| {
                    command
                        .keys(shortcuts, &all)
                        .into_iter()
                        .fold(Row::new(command.name.clone(), command.title(cx)), Row::keys)
                });
            palette = palette.group(text(cx, group[0].group, &[]), rows);
        }
        Some(palette.on_run(move |name, window, cx| {
            if let Some(command) = all.iter().find(|command| command.name == **name)
                && let Some(terminal) = this.read(cx).command_terminal()
            {
                run(command, &terminal, window, cx);
            }
        }))
    }
}

fn run(command: &Command, terminal: &Entity<RemoteTerminal>, window: &mut Window, cx: &mut App) {
    if command.context() == Some(crate::settings::window::CONTEXT) {
        if let Some(settings) = settings_window(cx) {
            let _ = settings.update(cx, |_, window, cx| {
                window.dispatch_action(command.action(), cx);
            });
        }
        return;
    }
    let terminal = terminal.read(cx);
    let focus = if command.context() == Some(FIND_INPUT) {
        let Some((query, _)) = &terminal.query else {
            return;
        };
        query.focus_handle(cx)
    } else {
        terminal.focus.clone()
    };
    window.focus(&focus, cx);
    window.dispatch_action(command.action(), cx);
}

fn settings_window(cx: &App) -> Option<WindowHandle<SettingsWindow>> {
    cx.windows()
        .into_iter()
        .find_map(|window| window.downcast())
}
