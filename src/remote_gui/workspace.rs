use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use ely_gpui_component::{
    buttons::{Button, ButtonVariant, IconButton, SegmentedControl},
    forms::TextInput,
    i18n::text,
    layout::SplitPane,
    lists::ListItem,
    menus::ContextMenu,
    primitives::IconName,
    shell::{ColumnShell, ShellColumn},
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    WindowOptions, div, prelude::FluentBuilder, px,
};
use loomterm_daemon::{
    layout::{Axis, Layout},
    protocol::TerminalStatus,
    workspace::{Edit, Group, Launch, PaneId, Tab, TabId, WorkspacePage},
};

use crate::{
    files::Files,
    git::panel::GitPanel,
    settings::{PanelTab, SettingsStore, StartIn},
    themes,
    workspace::{
        self as actions, CloseSession, LastSession, NewSession, NextPane, NextSession,
        PreviousPane, PreviousSession, SelectSession, SplitDown, SplitRight,
    },
};

use super::{Command, Connection, RemoteTerminal, Update, Updates, network::LaunchDefaults};

#[path = "workspace_menu.rs"]
mod menu;

pub fn open_workspace(root: PathBuf, cx: &mut App) -> anyhow::Result<()> {
    super::app::register_fonts(cx)?;
    SettingsStore::init(cx)?;
    crate::i18n::init(cx);
    crate::interface::init(cx);
    crate::settings::window::init(cx);
    crate::keymap::init(cx);
    #[cfg(target_os = "linux")]
    themes::omarchy::start(cx)?;
    let settings = SettingsStore::get(cx);
    let theme = themes::active(settings, cx.window_appearance(), cx);
    let (connection, updates, completed) =
        Connection::open_workspace(root, LaunchDefaults::new(settings, &theme))?;
    let quit = connection.clone();
    let mut completed = Some(completed);
    let window = cx.open_window(
        WindowOptions {
            window_min_size: Some(gpui::size(px(460.), px(300.))),
            ..Default::default()
        },
        |window, cx| {
            window.set_app_id(super::app::APP_ID);
            cx.new(|cx| RemoteWorkspace::new(connection, updates, theme, window, cx))
        },
    );
    if let Err(error) = window {
        quit.close();
        return Err(error);
    }
    cx.set_app_identity(super::app::APP_ID, actions::TITLE);
    cx.on_system_notification_response(|response, cx| {
        for handle in cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<RemoteWorkspace>())
        {
            let handled = handle.update(cx, |workspace, window, cx| {
                workspace.pressed(&response.tag, window, cx)
            });
            if handled.unwrap_or(false) {
                break;
            }
        }
    });
    cx.on_app_quit(move |_| {
        quit.close();
        let completed = completed.take();
        async move {
            if let Some(completed) = completed {
                let _ = completed.await;
            }
        }
    })
    .detach();
    cx.on_window_closed(|cx, _| {
        if cx
            .windows()
            .iter()
            .all(|w| w.downcast::<RemoteWorkspace>().is_none())
        {
            cx.quit();
        }
    })
    .detach();
    cx.activate(true);
    Ok(())
}

struct Pane {
    terminal: String,
    view: Entity<RemoteTerminal>,
    _focus: Subscription,
}

struct RemoteWorkspace {
    connection: Connection,
    theme: themes::TerminalTheme,
    revision: Option<u64>,
    tabs: Vec<Tab>,
    groups: Vec<Group>,
    selected: Option<TabId>,
    panes: BTreeMap<PaneId, Pane>,
    statuses: Vec<TerminalStatus>,
    files: Entity<Files>,
    git: Entity<GitPanel>,
    folder: PathBuf,
    notice: Option<String>,
    resize: Option<Task<()>>,
    editing: Option<menu::Editing>,
    _updates: Task<()>,
    _settings: Subscription,
}

impl RemoteWorkspace {
    fn new(
        connection: Connection,
        mut updates: Updates,
        theme: themes::TerminalTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let folder = dirs::home_dir()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let files = cx.new(|cx| {
            let mut files = Files::new(folder.clone());
            files.poll(cx);
            files
        });
        let git = cx.new(|cx| GitPanel::new(folder.clone(), window, cx));
        let updates = cx.spawn_in(window, async move |workspace, cx| {
            while let Some(updates) = updates.next().await {
                if workspace
                    .update_in(cx, |workspace, window, cx| {
                        for update in updates {
                            workspace.receive(update, window, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let settings = cx.observe_global_in::<SettingsStore>(window, |this, _, cx| {
            let settings = SettingsStore::get(cx).clone();
            this.theme = themes::active(&settings, cx.window_appearance(), cx);
            for pane in this.panes.values() {
                pane.view.update(cx, |view, cx| {
                    view.theme = this.theme.clone();
                    view.settings = settings.clone();
                    view.reproject();
                    cx.notify();
                });
            }
            cx.notify();
        });
        Self {
            connection,
            theme,
            revision: None,
            tabs: Vec::new(),
            groups: Vec::new(),
            selected: None,
            panes: BTreeMap::new(),
            statuses: Vec::new(),
            files,
            git,
            folder,
            notice: None,
            resize: None,
            editing: None,
            _updates: updates,
            _settings: settings,
        }
    }

    fn receive(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        let target = match &update {
            Update::Surface { terminal, .. }
            | Update::Images { terminal, .. }
            | Update::Finished { terminal, .. }
            | Update::Title(terminal, _)
            | Update::DesktopCommit { terminal, .. }
            | Update::DesktopCompleted { terminal, .. } => terminal,
            Update::Desktop(request) => &request.terminal,
            _ => {
                match update {
                    Update::Workspace(pages) => self.synchronize(pages, window, cx),
                    Update::Tabs(statuses) => {
                        self.statuses = statuses;
                        self.update_folder(cx);
                        cx.notify();
                    }
                    Update::Terminal(status) => {
                        if let Some(previous) = self
                            .statuses
                            .iter_mut()
                            .find(|entry| entry.terminal == status.terminal)
                        {
                            if previous.cwd == status.cwd && previous.title == status.title {
                                *previous = status;
                                return;
                            }
                            *previous = status;
                        } else {
                            self.statuses.push(status);
                        }
                        self.update_folder(cx);
                        cx.notify();
                    }
                    Update::Notice(notice) => {
                        self.notice = Some(notice);
                        cx.notify();
                    }
                    Update::Disconnected => {
                        self.revision = None;
                        for pane in self.panes.values() {
                            pane.view.update(cx, |view, cx| {
                                view.update_surface(Update::Disconnected, window, cx)
                            });
                        }
                        cx.notify();
                    }
                    _ => {}
                }
                return;
            }
        };
        let title_changed = matches!(update, Update::Title(..));
        if let Some(pane) = self.panes.values().find(|pane| pane.terminal == *target) {
            pane.view
                .update(cx, |view, cx| view.update_surface(update, window, cx));
            if title_changed && let Some(tab) = self.active() {
                window.set_window_title(&self.tab_name(tab, cx));
                cx.notify();
            }
        }
    }

    fn synchronize(
        &mut self,
        pages: Vec<WorkspacePage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = pages.first() else { return };
        let prior = self.active().map(|tab| (tab.id, tab.focused));
        let initial = self.revision.is_none();
        self.revision = Some(first.revision);
        self.groups.clone_from(&first.groups);
        self.selected = first.selected;
        self.notice = None;
        let mut old_panes = std::mem::take(&mut self.panes);
        self.tabs.clear();
        for page in pages {
            self.tabs.extend(page.tab);
            for state in page.panes {
                let Some(terminal) = state.terminal else {
                    continue;
                };
                let pane = old_panes
                    .remove(&state.id)
                    .filter(|p| p.terminal == terminal)
                    .unwrap_or_else(|| {
                        let view = cx.new(|cx| {
                            let mut view = RemoteTerminal::new(
                                self.connection.clone(),
                                None,
                                self.theme.clone(),
                                window,
                                cx,
                            );
                            view.active = Some(terminal.clone());
                            view
                        });
                        let id = state.id;
                        let focus = view.read(cx).focus.clone();
                        let subscription = cx.on_focus(&focus, window, move |this, _, cx| {
                            if let Some((tab, focused)) = this.active().map(|t| (t.id, t.focused))
                                && id != focused
                            {
                                this.edit(Edit::Select { tab, pane: id }, cx);
                            }
                        });
                        Pane {
                            terminal,
                            view,
                            _focus: subscription,
                        }
                    });
                self.panes.insert(state.id, pane);
            }
        }
        for pane in old_panes.values() {
            pane.view.update(cx, |view, cx| {
                view.set_visible(false, window, cx);
                view.clear_notifications(cx);
            });
        }
        let visible: Arc<[String]> = self
            .active()
            .into_iter()
            .flat_map(|tab| tab.layout.order())
            .filter_map(|id| self.panes.get(&id).map(|pane| pane.terminal.clone()))
            .collect::<Vec<_>>()
            .into();
        for pane in self.panes.values() {
            let visible = visible.clone();
            pane.view.update(cx, |view, cx| {
                let shown = visible.contains(&pane.terminal);
                view.viewport_group = if shown { visible } else { Arc::from([]) };
                view.set_visible(shown, window, cx);
            });
        }
        if let Some(tab) = self.active() {
            self.viewports(Some(tab.focused));
            if prior != Some((tab.id, tab.focused))
                && let Some(pane) = self.panes.get(&tab.focused)
            {
                let focus = pane.view.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
            window.set_window_title(&self.tab_name(tab, cx));
        } else {
            self.viewports(None);
            window.set_window_title(actions::TITLE);
            if initial {
                self.new_tab(cx);
            }
        }
        self.update_folder(cx);
        cx.notify();
    }

    fn active(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.selected)
    }

    fn viewports(&self, focused: Option<PaneId>) {
        let visible = self
            .active()
            .into_iter()
            .flat_map(|tab| tab.layout.order())
            .filter_map(|id| self.panes.get(&id).map(|pane| pane.terminal.clone()))
            .collect();
        let focused = focused
            .and_then(|id| self.panes.get(&id))
            .map(|pane| pane.terminal.clone());
        if let Err(error) = self
            .connection
            .send(None, Command::Viewports { visible, focused })
        {
            log::warn!("Workspace visibility: {error}");
        }
    }

    fn update_folder(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self
            .active()
            .and_then(|tab| self.panes.get(&tab.focused))
            .and_then(|pane| {
                self.statuses
                    .iter()
                    .find(|status| status.terminal == pane.terminal)
            })
            .map(|status| PathBuf::from(&status.cwd))
            .filter(|path| path.is_absolute())
        else {
            return;
        };
        if self.folder != folder {
            self.files
                .update(cx, |files, cx| files.show(&folder, None, cx));
            self.git.update(cx, |git, cx| git.show(&folder, cx));
            self.folder = folder;
        }
    }

    fn tab_name(&self, tab: &Tab, cx: &App) -> String {
        if !tab.name.is_empty() {
            return tab.name.clone();
        }
        let pane = self.panes.get(&tab.focused);
        pane.map(|pane| pane.view.read(cx).title.as_str())
            .filter(|title| !title.is_empty() && *title != actions::TITLE)
            .or_else(|| {
                pane.and_then(|pane| self.statuses.iter().find(|s| s.terminal == pane.terminal))
                    .map(|status| status.title.as_str())
                    .filter(|title| !title.is_empty())
            })
            .unwrap_or(actions::TITLE)
            .to_owned()
    }

    fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let Some(revision) = self.revision else {
            return;
        };
        if let Err(error) = self
            .connection
            .send(None, Command::WorkspaceEdit { revision, edit })
        {
            self.notice = Some(error.into());
            cx.notify();
        }
    }

    fn new_tab(&mut self, cx: &mut Context<Self>) {
        let settings = SettingsStore::get(cx);
        let cwd = match settings.start_in {
            StartIn::Home => dirs::home_dir(),
            StartIn::Folder => crate::settings::start_folder(&settings.start_folder).ok(),
            StartIn::Session => Some(self.folder.clone()),
        }
        .unwrap_or_else(|| self.folder.clone());
        let program = (!settings.shell.is_empty())
            .then(|| settings.shell.clone())
            .into_iter()
            .collect();
        self.edit(
            Edit::NewTab {
                name: String::new(),
                launch: Launch {
                    cwd,
                    program,
                    shell_integration: Some(true),
                },
            },
            cx,
        );
    }

    fn select(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(by) {
            let (id, pane) = (tab.id, tab.focused);
            if Some(id) != self.selected {
                self.edit(Edit::Select { tab: id, pane }, cx);
            } else if let Some(pane) = self.panes.get(&pane) {
                let focus = pane.view.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
        }
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| Some(t.id) == self.selected) else {
            return;
        };
        let count = self.tabs.len();
        self.select(
            (index + if forward { 1 } else { count - 1 }) % count,
            window,
            cx,
        );
    }

    fn step_pane(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active() else { return };
        let order = tab.layout.order();
        let Some(index) = order.iter().position(|&p| p == tab.focused) else {
            return;
        };
        let count = order.len();
        let next = order[(index + if forward { 1 } else { count - 1 }) % count];
        if let Some(pane) = self.panes.get(&next) {
            let focus = pane.view.read(cx).focus.clone();
            window.focus(&focus, cx);
        } else if next != tab.focused {
            self.edit(
                Edit::Select {
                    tab: tab.id,
                    pane: next,
                },
                cx,
            );
        }
    }

    fn split(&mut self, axis: Axis, cx: &mut Context<Self>) {
        if let Some(tab) = self.active() {
            self.edit(
                Edit::Duplicate {
                    tab: tab.id,
                    pane: tab.focused,
                    axis,
                },
                cx,
            );
        }
    }

    fn pressed(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        for (&id, pane) in &self.panes {
            let handled = pane
                .view
                .update(cx, |view, cx| view.notification_pressed_in(tag, false, cx));
            let Some(focus) = handled else { continue };
            if focus && let Some(tab) = self.tabs.iter().find(|tab| tab.layout.contains(id)) {
                let edit = Edit::Select {
                    tab: tab.id,
                    pane: id,
                };
                self.edit(edit, cx);
                window.activate_window();
            }
            return true;
        }
        false
    }

    fn draw(
        &self,
        tab: TabId,
        focused: PaneId,
        layout: &Layout<PaneId>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        match layout {
            Layout::Pane(id) => {
                let id = *id;
                let content =
                    self.panes.get(&id).map_or_else(
                        || {
                            Button::new(
                                ("open-pane", id.0 as usize),
                                text(cx, "et.session.new", &[]),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit(Edit::Open { pane: id }, cx)
                            }))
                            .into_any_element()
                        },
                        |pane| pane.view.clone().into_any_element(),
                    );
                let edge = if id == focused {
                    cx.theme().colors.border_strong
                } else {
                    cx.theme().colors.border
                };
                div()
                    .size_full()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .relative()
                    .border_1()
                    .border_color(edge)
                    .child(content)
                    .into_any_element()
            }
            Layout::Split(axis, ratio, lhs, rhs) => {
                let (first, second) = (lhs.first(), rhs.first());
                let axis = match axis {
                    Axis::Horizontal => gpui::Axis::Horizontal,
                    Axis::Vertical => gpui::Axis::Vertical,
                };
                let handle = cx.entity().downgrade();
                SplitPane::new(
                    SharedString::from(format!("shared-split-{}-{}", first.0, second.0)),
                    axis,
                    cx.theme().pane_min().to_pixels(window.rem_size()),
                )
                .edges()
                .sizes(&[*ratio, 1. - ratio])
                .on_resize(move |shares, _, app| {
                    let ratio = shares[0].clamp(0.001, 0.999);
                    let _ = handle.update(app, |this, cx| {
                        this.resize = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(180))
                                .await;
                            let _ = this.update(cx, |this, cx| {
                                this.edit(
                                    Edit::Resize {
                                        tab,
                                        first,
                                        second,
                                        ratio,
                                    },
                                    cx,
                                )
                            });
                        }));
                    });
                })
                .pane(self.draw(tab, focused, lhs, window, cx))
                .pane(self.draw(tab, focused, rhs, window, cx))
                .into_any_element()
            }
        }
    }
}

impl Render for RemoteWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = SettingsStore::get(cx).clone();
        let new = IconButton::new("workspace-new", IconName::Plus)
            .size(ControlSize::Sm)
            .variant(ButtonVariant::Ghost)
            .tooltip(text(cx, "et.session.new", &[]))
            .on_click(cx.listener(|this, _, _, cx| this.new_tab(cx)));
        let mut shell = ColumnShell::new("workspace")
            .headers(!window.is_fullscreen())
            .on_close(|window, _| window.remove_window());
        if settings.show_sessions {
            let row = |(index, tab): (usize, &Tab)| {
                let id = tab.id;
                let item = ListItem::new(("workspace-tab", id.0 as usize), self.tab_name(tab, cx))
                    .selected(Some(id) == self.selected)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.select(index, window, cx)),
                    )
                    .trailing(
                        IconButton::new(("workspace-close-tab", id.0 as usize), IconName::X)
                            .size(ControlSize::Sm)
                            .variant(ButtonVariant::Ghost)
                            .tooltip(text(cx, "et.session.close", &[]))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.edit(Edit::CloseTab { tab: id }, cx);
                            })),
                    );
                self.tab_menu(item, index, tab, cx)
            };
            let mut list = div()
                .id("workspace-tabs")
                .size_full()
                .overflow_y_scroll()
                .p_2()
                .children(
                    self.tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, tab)| tab.group.is_none())
                        .map(row),
                );
            for group in &self.groups {
                list = list.child(self.group_header(group, cx)).children(
                    self.tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, tab)| tab.group == Some(group.id))
                        .map(row),
                );
            }
            shell = shell.column(
                ShellColumn::new("sessions")
                    .width(px(settings.sessions_width))
                    .action(new)
                    .child(list),
            );
        }
        let active = self.active();
        let title = active.map_or_else(|| actions::TITLE.to_owned(), |tab| self.tab_name(tab, cx));
        shell = shell.column(
            ShellColumn::new("terminal").title(title).child(
                div()
                    .size_full()
                    .relative()
                    .children(
                        active.map(|tab| self.draw(tab.id, tab.focused, &tab.layout, window, cx)),
                    )
                    .children(self.notice.iter().map(|notice| {
                        div()
                            .absolute()
                            .bottom(px(8.))
                            .left(px(8.))
                            .child(notice.clone())
                    })),
            ),
        );
        if settings.show_panel {
            let chosen = match settings.panel {
                PanelTab::Git => "git",
                PanelTab::Files => "files",
            };
            let switch = SegmentedControl::new("panel-tab", chosen)
                .size(ControlSize::Sm)
                .segment("git", text(cx, "et.panel.git", &[]), None)
                .segment("files", text(cx, "et.panel.files", &[]), None)
                .on_change(|value, _, cx| {
                    let panel = if value.as_ref() == "git" {
                        PanelTab::Git
                    } else {
                        PanelTab::Files
                    };
                    let _ = SettingsStore::update(cx, |settings| settings.panel = panel);
                });
            let panel = match settings.panel {
                PanelTab::Git => self.git.clone().into_any_element(),
                PanelTab::Files => self.files.clone().into_any_element(),
            };
            shell = shell.column(
                ShellColumn::new("panel")
                    .width(px(settings.panel_width))
                    .action(
                        IconButton::new("workspace-settings", IconName::Settings)
                            .size(ControlSize::Sm)
                            .tooltip(text(cx, "et.settings.title", &[]))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(crate::settings::window::OpenSettings),
                                    cx,
                                )
                            }),
                    )
                    .child(div().flex_none().child(switch))
                    .child(div().flex_1().min_h_0().p_2().child(panel)),
            );
        }
        crate::interface::dress(div(), cx)
            .size_full()
            .key_context(actions::CONTEXT)
            .map(crate::menus::window_actions)
            .on_action(cx.listener(|this, _: &NewSession, _, cx| this.new_tab(cx)))
            .on_action(cx.listener(|this, _: &CloseSession, _, cx| {
                if let Some(pane) = this.active().map(|t| t.focused) {
                    this.edit(Edit::ClosePane { pane }, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextSession, window, cx| this.step(true, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousSession, window, cx| this.step(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &LastSession, window, cx| {
                if let Some(index) = this.tabs.len().checked_sub(1) {
                    this.select(index, window, cx);
                }
            }))
            .on_action(cx.listener(|this, action: &SelectSession, window, cx| {
                this.select(action.0, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NextPane, window, cx| this.step_pane(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousPane, window, cx| this.step_pane(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| this.split(Axis::Horizontal, cx)))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| this.split(Axis::Vertical, cx)))
            .on_action(cx.listener(|this, action: &actions::MovePane, _, cx| {
                if let Some(tab) = this.active()
                    && let Some(second) = tab.layout.neighbor(tab.focused, action.0)
                {
                    this.edit(
                        Edit::Swap {
                            tab: tab.id,
                            first: tab.focused,
                            second,
                        },
                        cx,
                    );
                }
            }))
            .child(shell)
    }
}

impl Drop for RemoteWorkspace {
    fn drop(&mut self) {
        self.connection.close();
    }
}
