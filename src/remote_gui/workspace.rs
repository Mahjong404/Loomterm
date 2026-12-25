use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use ely_gpui_component::{
    buttons::{Button, ButtonVariant, IconButton, SegmentedControl},
    forms::TextInput,
    i18n::text,
    layout::SplitPane,
    lists::{List, ListItem},
    menus::ContextMenu,
    motion,
    primitives::{IconName, Tooltip},
    shell::{ColumnShell, ResizeBorder, ShellColumn},
    theme::{ActiveTheme, ControlSize, IconSize},
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, prelude::FluentBuilder, px,
};
use loomterm_daemon::{
    layout::{Axis, Layout},
    protocol::{AgentPhase, TerminalState, TerminalStatus},
    workspace::{Edit, Group, GroupId, Launch, PaneId, Tab, TabId, WorkspacePage},
};

use crate::{
    blur::Blur,
    files::{Files, Here},
    git::panel::{Acted, GitPanel},
    sessions::{
        self,
        orb::{self, Look},
    },
    settings::{PanelTab, SettingsStore, StartIn},
    themes,
    workspace::{
        self as actions, CloseSession, LastSession, NewSession, NextPane, NextSession,
        PreviousPane, PreviousSession, SelectSession, SplitDown, SplitRight, TogglePanel,
        ToggleSessions, toggles, wallpaper,
        widths::{Dragged, Side},
    },
};

use super::{Command, Connection, RemoteTerminal, Update, Updates, network::LaunchDefaults};

#[path = "workspace_commands.rs"]
mod commands;
#[path = "workspace_menu.rs"]
mod menu;
#[path = "ssh.rs"]
mod ssh;

pub fn open_workspace(
    root: PathBuf,
    asked: super::app::args::Args,
    cx: &mut App,
) -> super::app::Startup {
    super::app::start_gui(cx)?;
    let settings = SettingsStore::get(cx);
    let theme = themes::active(settings, cx.window_appearance(), cx);
    let initial = match (asked.folder, asked.command) {
        (folder, Some((program, args))) => Some(Launch {
            cwd: match folder {
                Some(folder) => folder,
                None => std::env::current_dir()?,
            },
            program: std::iter::once(program).chain(args).collect(),
            shell_integration: Some(false),
        }),
        (Some(folder), None) => Some(shell_at(folder, settings)),
        (None, None) => asked.title.as_ref().map(|_| {
            let home = || dirs::home_dir().unwrap_or_else(|| root.clone());
            let folder = match settings.start_in {
                StartIn::Folder => {
                    crate::settings::start_folder(&settings.start_folder).unwrap_or_else(|_| home())
                }
                StartIn::Home | StartIn::Session => home(),
            };
            shell_at(folder, settings)
        }),
    }
    .map(|launch| (launch, asked.title.unwrap_or_default()));
    let (connection, updates, completed) =
        Connection::open_workspace(root, LaunchDefaults::new(settings, &theme))?;
    let quit = connection.clone();
    let mut completed = Some(completed);
    let window = super::app::open_main_window(cx, move |window, cx| {
        cx.new(|cx| {
            super::app::keep_bounds(window, cx);
            RemoteWorkspace::new(connection, updates, theme, initial, window, cx)
        })
    });
    Ok(cx.spawn(async move |cx| {
        let result = match window {
            Ok(opening) => opening.await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            quit.close();
            return Err(error);
        }
        cx.update(move |cx| {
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
        });
        Ok(())
    }))
}

pub fn open_dropped_folder(url: &str, cx: &mut App) -> Option<anyhow::Result<()>> {
    let main = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<RemoteWorkspace>())?;
    Some((|| {
        let folder = super::app::dropped_folder(url)?;
        main.update(cx, |workspace, window, cx| {
            window.activate_window();
            let launch = shell_at(folder, SettingsStore::get(cx));
            if workspace.revision.is_none() {
                anyhow::ensure!(
                    workspace.initial.is_none(),
                    "Workspace already has a pending launch"
                );
                workspace.initial = Some((launch, String::new()));
            } else {
                workspace.launch_tab(launch, cx);
            }
            Ok(())
        })?
    })())
}

fn shell_at(cwd: PathBuf, settings: &crate::settings::Settings) -> Launch {
    Launch {
        cwd,
        program: (!settings.shell.is_empty())
            .then(|| settings.shell.clone())
            .into_iter()
            .collect(),
        shell_integration: Some(true),
    }
}

struct Pane {
    terminal: String,
    view: Entity<RemoteTerminal>,
    _focus: Subscription,
}

struct RemoteWorkspace {
    connection: Connection,
    theme: themes::TerminalTheme,
    background: Blur,
    dragged: Dragged,
    revision: Option<u64>,
    initial: Option<(Launch, String)>,
    tabs: Vec<Tab>,
    groups: Vec<Group>,
    selected: Option<TabId>,
    panes: BTreeMap<PaneId, Pane>,
    statuses: Vec<TerminalStatus>,
    orbs: BTreeMap<String, (Look, Instant)>,
    orb_tick: Option<Task<()>>,
    files: Entity<Files>,
    ssh_files: ssh::Follow,
    git: Entity<GitPanel>,
    found_shells: Vec<crate::profiles::Found>,
    choosing_folder: bool,
    folder: PathBuf,
    notice: Option<String>,
    resize: Option<Task<()>>,
    editing: Option<menu::Editing>,
    commands_open: bool,
    _updates: Task<()>,
    _settings: Subscription,
    _palette: Subscription,
    _here: Subscription,
    _acted: Subscription,
}

impl RemoteWorkspace {
    fn new(
        connection: Connection,
        mut updates: Updates,
        theme: themes::TerminalTheme,
        initial: Option<(Launch, String)>,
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
        let here = cx.subscribe(&files, |this, _, Here(folder), cx| {
            let launch = shell_at(folder.clone(), SettingsStore::get(cx));
            this.launch_tab(launch, cx);
        });
        let acted = cx.subscribe(&git, |this, _, _: &Acted, cx| {
            this.files.update(cx, |files, cx| {
                if files.remote().is_none() {
                    files.show(&this.folder, None, cx);
                }
            });
        });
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
        let settings = cx.observe_global_in::<SettingsStore>(window, |this, window, cx| {
            let settings = SettingsStore::get(cx).clone();
            this.background.follow(window, &settings);
            this.apply_settings(settings, cx);
        });
        let palette = cx.observe_global_in::<themes::ActivePalette>(window, |this, _, cx| {
            this.apply_settings(SettingsStore::get(cx).clone(), cx);
        });
        Self {
            connection,
            theme,
            background: Blur::new(window, SettingsStore::get(cx)),
            dragged: Dragged::default(),
            revision: None,
            initial,
            tabs: Vec::new(),
            groups: Vec::new(),
            selected: None,
            panes: BTreeMap::new(),
            statuses: Vec::new(),
            orbs: BTreeMap::new(),
            orb_tick: None,
            files,
            ssh_files: ssh::Follow::default(),
            git,
            found_shells: crate::profiles::detected(),
            choosing_folder: false,
            folder,
            notice: None,
            resize: None,
            editing: None,
            commands_open: false,
            _updates: updates,
            _settings: settings,
            _palette: palette,
            _here: here,
            _acted: acted,
        }
    }

    fn apply_settings(&mut self, settings: crate::settings::Settings, cx: &mut Context<Self>) {
        self.update_folder(cx);
        self.theme = themes::active(&settings, cx.window_appearance(), cx);
        let defaults = LaunchDefaults::new(&settings, &self.theme);
        for pane in self.panes.values() {
            pane.view.update(cx, |view, cx| {
                view.theme = self.theme.clone();
                view.settings = settings.clone();
                view.reproject();
                cx.notify();
            });
        }
        if let Err(error) = self.connection.send(None, Command::Defaults(defaults)) {
            log::debug!("Workspace settings: {error}");
        }
        cx.notify();
    }

    fn side_column(&self, side: Side, cx: &Context<Self>) -> ShellColumn {
        let workspace = cx.entity();
        self.dragged.column(side, cx, move |width: Pixels, _, cx| {
            workspace.update(cx, |this, cx| {
                this.dragged.drag(side, width, |this| &mut this.dragged, cx);
            });
        })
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
                    Update::Handoff => {
                        window.activate_window();
                        cx.activate(true);
                        if !window.is_window_active() {
                            window.request_attention();
                        }
                    }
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
                            if previous.cwd == status.cwd
                                && previous.title == status.title
                                && previous.remote == status.remote
                                && previous.agent == status.agent
                                && previous.command_status == status.command_status
                                && matches!(previous.state, TerminalState::Running)
                                    == matches!(status.state, TerminalState::Running)
                            {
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
                        self.update_folder(cx);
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
        let first_view = self.revision.is_none();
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
        }
        if let Some((launch, name)) = self.initial.take() {
            self.edit(Edit::NewTab { launch, name }, cx);
        } else if first_view && self.tabs.is_empty() {
            self.new_tab(cx);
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
        let status = self
            .active()
            .and_then(|tab| self.panes.get(&tab.focused))
            .and_then(|pane| {
                self.statuses
                    .iter()
                    .find(|status| status.terminal == pane.terminal)
            });
        let folder = status.map(|status| PathBuf::from(status.local_cwd()));
        let settings = SettingsStore::get(cx);
        let source = status.and_then(|status| {
            let remote = status.remote.as_ref()?;
            (self.revision.is_some()
                && settings.show_panel
                && settings.panel == PanelTab::Files
                && matches!(status.state, TerminalState::Running)
                && status.cwd.starts_with('/'))
            .then(|| ssh::Source {
                terminal: status.terminal.clone(),
                host: remote.host.clone(),
                cwd: status.cwd.clone(),
            })
        });
        let source_changed = self.ssh_files.source != source;
        let local_changed = folder
            .as_ref()
            .is_some_and(|path| path.is_absolute() && *path != self.folder);
        if let Some(folder) = folder.filter(|_| local_changed) {
            self.git.update(cx, |git, cx| git.show(&folder, cx));
            self.folder = folder;
        }
        if source_changed || (local_changed && source.is_none()) {
            self.files
                .update(cx, |files, cx| files.show(&self.folder, None, cx));
        }
        if source_changed {
            self.ssh_files.source = source.clone();
            self.ssh_files.task =
                source.map(|source| ssh::follow(self.connection.clone(), source, cx));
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

    fn tab_status(&self, tab: &Tab) -> Option<&TerminalStatus> {
        let pane = self.panes.get(&tab.focused)?;
        self.statuses
            .iter()
            .find(|status| status.terminal == pane.terminal)
    }

    fn tick_orbs(&mut self, now: Instant, cx: &mut Context<Self>) {
        self.orbs.retain(|id, _| {
            self.statuses
                .iter()
                .any(|status| &status.terminal == id && status.agent.is_some())
        });
        let mut moving = false;
        for status in &self.statuses {
            let Some(look) = status.agent.map(agent_look) else {
                continue;
            };
            let state = self
                .orbs
                .entry(status.terminal.clone())
                .or_insert((look, now));
            if state.0 != look {
                *state = (look, now);
            }
            moving |= orb::moves(look, now.saturating_duration_since(state.1));
        }
        if moving && self.orb_tick.is_none() {
            self.orb_tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(orb::wait(now)).await;
                let _ = this.update(cx, |this, cx| {
                    this.orb_tick = None;
                    cx.notify();
                });
            }));
        }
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
        let cwd = self.start_folder(settings);
        self.launch_tab(shell_at(cwd, settings), cx);
    }

    fn start_folder(&self, settings: &crate::settings::Settings) -> PathBuf {
        match settings.start_in {
            StartIn::Home => dirs::home_dir(),
            StartIn::Folder => crate::settings::start_folder(&settings.start_folder).ok(),
            StartIn::Session => Some(self.folder.clone()),
        }
        .unwrap_or_else(|| self.folder.clone())
    }

    fn launch_tab(&mut self, launch: Launch, cx: &mut Context<Self>) {
        self.edit(
            Edit::NewTab {
                name: String::new(),
                launch,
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
                div()
                    .size_full()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .relative()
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
                .pane(self.draw(tab, lhs, window, cx))
                .pane(self.draw(tab, rhs, window, cx))
                .into_any_element()
            }
        }
    }
}

impl Render for RemoteWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.background.fit(window);
        let settings = SettingsStore::get(cx).clone();
        let now = Instant::now();
        if settings.show_sessions {
            self.tick_orbs(now, cx);
        }
        let left = toggles::column_toggle(
            ("toggle-sessions", IconName::PanelLeft),
            (
                settings.show_sessions,
                ["et.tip.hide_sessions", "et.tip.show_sessions"],
            ),
            |settings| settings.show_sessions = !settings.show_sessions,
            cx,
        );
        let right = toggles::column_toggle(
            ("toggle-panel", IconName::PanelRight),
            (
                settings.show_panel,
                ["et.tip.hide_panel", "et.tip.show_panel"],
            ),
            |settings| settings.show_panel = !settings.show_panel,
            cx,
        );
        let end = div()
            .flex()
            .items_center()
            .gap_2()
            .child(right)
            .children(toggles::gear(cx));
        let new = IconButton::new("workspace-new", IconName::Plus)
            .size(ControlSize::Sm)
            .variant(ButtonVariant::Ghost)
            .tooltip(text(cx, "et.session.new", &[]))
            .on_click(cx.listener(|this, _, _, cx| this.new_tab(cx)));
        let mut shell = ColumnShell::new("workspace")
            .glass()
            .headers(!window.is_fullscreen())
            .on_close(|window, _| window.remove_window());
        // Animate the column content so pane geometry changes only once per toggle.
        let mut left = Some(left);
        if settings.show_sessions {
            let home = dirs::home_dir();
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
                let item = if let Some(status) = self.tab_status(tab) {
                    let folder = match &status.remote {
                        Some(remote) => {
                            sessions::one_line(&format!("{}:{}", remote.host, status.cwd))
                        }
                        None => sessions::shown(Path::new(&status.cwd), home.as_deref()),
                    };
                    let mark = self.orbs.get(&status.terminal).map(|&(look, since)| {
                        let theme = cx.theme();
                        let colors = &theme.colors;
                        let (color, label) = match look {
                            Look::Working(_) => (colors.info, "et.status.working"),
                            Look::Waiting => (colors.warning, "et.status.waiting"),
                            Look::Error => (colors.danger, "et.status.error"),
                            Look::Done => (colors.success, "et.status.done"),
                            Look::Idle => (colors.fg_muted, "et.status.idle"),
                        };
                        div()
                            .id(("workspace-agent", id.0 as usize))
                            .size(theme.icon_size(IconSize::Xl))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hoverable_tooltip(Tooltip::text(text(cx, label, &[])))
                            .child(orb::lattice(look, color, now, since))
                    });
                    let item = item.description(folder);
                    match mark {
                        Some(mark) => item.leading(mark),
                        None => item,
                    }
                } else {
                    item
                };
                self.tab_menu(item, index, tab, cx)
            };
            let block = |group: Option<GroupId>| {
                let rows = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, tab)| tab.group == group)
                    .collect::<Vec<_>>();
                if settings.drag_sessions {
                    let key = ("tab-block", group.map_or(0, |id| id.0) as usize);
                    let ids = rows.iter().map(|(_, tab)| tab.id).collect::<Vec<_>>();
                    let workspace = cx.entity();
                    let reorder = motion::Reorder::new(key).on_reorder(move |from, to, _, cx| {
                        workspace.update(cx, |this, cx| {
                            let (Some(&tab), Some(&target)) = (ids.get(from), ids.get(to)) else {
                                return;
                            };
                            if let Some(index) = this
                                .tabs
                                .iter()
                                .position(|entry| entry.id == target && entry.group == group)
                                && this
                                    .tabs
                                    .iter()
                                    .any(|entry| entry.id == tab && entry.group == group)
                            {
                                this.edit(Edit::MoveTab { tab, index }, cx);
                            }
                        });
                    });
                    rows.into_iter()
                        .fold(reorder, |list, entry| {
                            let id = entry.1.id.0.to_string();
                            list.row(id, div().pb_0p5().child(row(entry)))
                        })
                        .into_any_element()
                } else {
                    List::new()
                        .children(rows.into_iter().map(row))
                        .into_any_element()
                }
            };
            let mut list = div()
                .id("workspace-tabs")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_2()
                .child(block(None));
            for group in &self.groups {
                list = list
                    .child(self.group_header(group, cx))
                    .child(block(Some(group.id)));
            }
            shell = shell.column(
                self.side_column(Side::Sessions, cx)
                    .leading(left.take().expect("sessions toggle"))
                    .action(self.commands_button(cx))
                    .action(new)
                    .action(self.profiles(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .size_full()
                            .child(list)
                            .children(self.pinned_commands(cx)),
                    ),
            );
        }
        let active = self.active();
        let title = active.map_or_else(|| actions::TITLE.to_owned(), |tab| self.tab_name(tab, cx));
        let mut terminal = ShellColumn::new("terminal").title(title).child(
            div()
                .size_full()
                .relative()
                .children(active.map(|tab| self.draw(tab.id, &tab.layout, window, cx)))
                .child(wallpaper::ruler())
                .children(self.notice.iter().map(|notice| {
                    div()
                        .absolute()
                        .bottom(px(8.))
                        .left(px(8.))
                        .child(notice.clone())
                })),
        );
        if let Some(left) = left {
            terminal = terminal.leading(left);
        }
        if settings.show_panel {
            let chosen = match settings.panel {
                PanelTab::Git => "git",
                PanelTab::Files => "files",
            };
            let switch = SegmentedControl::new("panel-tab", chosen)
                .size(ControlSize::Sm)
                .segment("git", text(cx, "et.panel.git", &[]), None)
                .segment("files", text(cx, "et.panel.files", &[]), None)
                .on_change(|value, _, cx| toggles::show_tab(value, cx));
            let panel = match settings.panel {
                PanelTab::Git => self.git.clone().into_any_element(),
                PanelTab::Files => self.files.clone().into_any_element(),
            };
            shell = shell.column(terminal).column(
                self.side_column(Side::Panel, cx).action(end).child(
                    div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .child(div().flex().justify_center().px_2().pt_2().child(switch))
                        .child(div().flex_1().min_h_0().p_2().child(panel)),
                ),
            );
        } else {
            shell = shell.column(terminal.action(end));
        }
        let root = div()
            .size_full()
            .key_context(actions::CONTEXT)
            .map(crate::menus::window_actions)
            .on_action(cx.listener(|_, _: &ToggleSessions, _, cx| {
                toggles::toggle(
                    |settings| settings.show_sessions = !settings.show_sessions,
                    cx,
                )
            }))
            .on_action(cx.listener(|_, _: &TogglePanel, _, cx| {
                toggles::toggle(|settings| settings.show_panel = !settings.show_panel, cx)
            }))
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
            .child(
                ResizeBorder::new()
                    .when(self.background.see_through(), ResizeBorder::glass)
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .children(wallpaper::paint(
                                &settings,
                                cx.theme().colors.bg,
                                window,
                                cx,
                            ))
                            .child(shell),
                    ),
            );
        crate::interface::dress(div(), cx)
            .relative()
            .size_full()
            .child(root)
            .children(self.commands_palette(cx))
    }
}

fn agent_look(agent: AgentPhase) -> Look {
    match agent {
        AgentPhase::Idle => Look::Idle,
        AgentPhase::Working => Look::Working(None),
        AgentPhase::Done => Look::Done,
        AgentPhase::Blocked => Look::Waiting,
        AgentPhase::Error => Look::Error,
    }
}

impl Drop for RemoteWorkspace {
    fn drop(&mut self) {
        self.connection.close();
    }
}
