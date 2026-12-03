use ely_gpui_component::{
    forms::{Input, InputEvent},
    menus::{Menu, MenuItem, OverflowMenu},
};
use gpui::{Focusable, MouseButton, PathPromptOptions};
use loomterm_daemon::workspace::GroupId;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Name {
    Tab(TabId),
    Group(GroupId),
}

pub(super) struct Editing {
    target: Name,
    input: Entity<TextInput>,
    _events: Subscription,
}

impl RemoteWorkspace {
    pub(super) fn profiles(&self, cx: &Context<Self>) -> OverflowMenu {
        let workspace = cx.entity();
        let chooser = workspace.clone();
        crate::profiles::menu_button(
            &self.found_shells,
            cx,
            move |program, folder, _, cx| {
                workspace.update(cx, |this, cx| {
                    let cwd = folder.unwrap_or_else(|| this.start_folder(SettingsStore::get(cx)));
                    this.launch_tab(
                        Launch {
                            cwd,
                            program,
                            shell_integration: Some(true),
                        },
                        cx,
                    );
                });
            },
            move |window, cx| {
                chooser.update(cx, |this, cx| this.choose_folder(window, cx));
            },
        )
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.choosing_folder {
            return;
        }
        self.choosing_folder = true;
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(text(cx, "et.files.choose_folder", &[])),
        });
        cx.spawn_in(window, async move |workspace, cx| {
            let result = selected.await;
            let _ = workspace.update_in(cx, |this, _, cx| {
                this.choosing_folder = false;
                match result {
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                        this.launch_tab(shell_at(paths.remove(0), SettingsStore::get(cx)), cx);
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => this.notice = Some(format!("{error:#}")),
                    Err(error) => this.notice = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rename(&mut self, target: Name, window: &mut Window, cx: &mut Context<Self>) {
        let name = match target {
            Name::Tab(id) => self
                .tabs
                .iter()
                .find(|tab| tab.id == id)
                .map(|tab| self.tab_name(tab, cx)),
            Name::Group(id) => self
                .groups
                .iter()
                .find(|group| group.id == id)
                .map(|group| group.name.clone()),
        };
        let Some(name) = name else { return };
        let input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx);
            input.set_text(name.clone(), cx);
            input.select(0..name.len(), cx);
            input
        });
        let events = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::Submit | InputEvent::Blur) {
                this.end_rename(target, true, window, cx);
            }
        });
        let focus = input.focus_handle(cx);
        self.editing = Some(Editing {
            target,
            input,
            _events: events,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn end_rename(
        &mut self,
        target: Name,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .editing
            .as_ref()
            .is_some_and(|editing| editing.target == target)
        {
            return;
        }
        let editor = self.editing.take().expect("active editor");
        if save {
            let name = editor.input.read(cx).text().trim().to_owned();
            self.edit(
                match target {
                    Name::Tab(tab) => Edit::RenameTab { tab, name },
                    Name::Group(group) => Edit::RenameGroup { group, name },
                },
                cx,
            );
        }
        if editor.input.focus_handle(cx).is_focused(window)
            && let Some(pane) = self.active().and_then(|tab| self.panes.get(&tab.focused))
        {
            let focus = pane.view.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn editor(&self, target: Name, cx: &Context<Self>) -> Option<gpui::Div> {
        let editing = self
            .editing
            .as_ref()
            .filter(|editing| editing.target == target)?;
        Some(
            div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(
                    cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.end_rename(target, false, window, cx);
                        }
                    }),
                )
                .child(Input::new(&editing.input).size(ControlSize::Sm)),
        )
    }

    fn edit_item(edit: Edit, label: SharedString, icon: IconName, cx: &Context<Self>) -> MenuItem {
        let workspace = cx.entity();
        MenuItem::new(label)
            .icon(icon)
            .on_click(move |_, cx| workspace.update(cx, |this, cx| this.edit(edit.clone(), cx)))
    }

    pub(super) fn tab_menu(
        &self,
        item: ListItem,
        index: usize,
        tab: &Tab,
        cx: &Context<Self>,
    ) -> AnyElement {
        let target = Name::Tab(tab.id);
        if let Some(input) = self.editor(target, cx) {
            return item.editor(input).into_any_element();
        }
        if !SettingsStore::get(cx).session_menu {
            return item.into_any_element();
        }
        let owner = cx.entity();
        let id = tab.id;
        let mut menu = Menu::new()
            .item(
                MenuItem::new(text(cx, "et.session.rename", &[]))
                    .icon(IconName::Pencil)
                    .on_click(move |window, cx| {
                        owner.update(cx, |this, cx| this.rename(target, window, cx))
                    }),
            )
            .item(Self::edit_item(
                Edit::Duplicate {
                    tab: id,
                    pane: tab.focused,
                    axis: Axis::Horizontal,
                },
                text(cx, "et.session.duplicate", &[]),
                IconName::Copy,
                cx,
            ));
        if let Some(index) = index.checked_sub(1) {
            menu = menu.item(Self::edit_item(
                Edit::MoveTab { tab: id, index },
                text(cx, "et.keys.move_pane_up", &[]),
                IconName::ChevronUp,
                cx,
            ));
        }
        if index + 1 < self.tabs.len() {
            menu = menu.item(Self::edit_item(
                Edit::MoveTab {
                    tab: id,
                    index: index + 1,
                },
                text(cx, "et.keys.move_pane_down", &[]),
                IconName::ChevronDown,
                cx,
            ));
        }
        let label = text(
            cx,
            "et.group.default",
            &[("number", &(self.groups.len() + 1).to_string())],
        )
        .to_string();
        menu = menu.separator().item(Self::edit_item(
            Edit::NewGroup {
                name: label,
                tab: Some(id),
            },
            text(cx, "et.group.new", &[]),
            IconName::FolderPlus,
            cx,
        ));
        for group in &self.groups {
            if Some(group.id) == tab.group {
                continue;
            }
            menu = menu.item(Self::edit_item(
                Edit::GroupTab {
                    tab: id,
                    group: Some(group.id),
                },
                text(cx, "et.group.move", &[("name", &group.name)]),
                IconName::Folder,
                cx,
            ));
        }
        if tab.group.is_some() {
            menu = menu.item(Self::edit_item(
                Edit::GroupTab {
                    tab: id,
                    group: None,
                },
                text(cx, "et.group.leave", &[]),
                IconName::Minus,
                cx,
            ));
        }
        ContextMenu::new(("workspace-tab-menu", id.0 as usize), menu)
            .w_full()
            .child(item)
            .into_any_element()
    }

    pub(super) fn group_header(&self, group: &Group, cx: &Context<Self>) -> AnyElement {
        let target = Name::Group(group.id);
        let header = div().px_2().pt_2();
        if let Some(input) = self.editor(target, cx) {
            return header.child(input).into_any_element();
        }
        let header = header.child(group.name.clone());
        if !SettingsStore::get(cx).session_menu {
            return header.into_any_element();
        }
        let workspace = cx.entity();
        let id = group.id;
        let menu = Menu::new()
            .item(
                MenuItem::new(text(cx, "et.group.rename", &[]))
                    .icon(IconName::Pencil)
                    .on_click(move |window, cx| {
                        workspace.update(cx, |this, cx| this.rename(target, window, cx))
                    }),
            )
            .item(Self::edit_item(
                Edit::DeleteGroup { group: id },
                text(cx, "et.group.ungroup", &[]),
                IconName::Minus,
                cx,
            ));
        ContextMenu::new(("workspace-group-menu", id.0 as usize), menu)
            .w_full()
            .child(header)
            .into_any_element()
    }
}
