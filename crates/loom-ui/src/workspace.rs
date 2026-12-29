use crate::{
    Command, DesktopEnv, DesktopState, Dispatch, Frame, Preferences, ThemeTokens,
    readonly_panel::Panel,
    settings::Updates,
    shell::Shell,
    terminal_canvas::ImeState,
    theme::{
        LayeredGlass, StartDirMode, resolve_tokens, resolve_window_background, sync_ely_theme,
    },
};
use gpui::{Context, FocusHandle, Window, WindowAppearance, WindowBackgroundAppearance};
use loom_core::{AgentFilter, ContentRef, FocusReport, Pane, ReadKey, Tab};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Instant};

pub(crate) fn terminal(p: &Pane) -> &String {
    let ContentRef::Terminal(t) = &p.content;
    &t.terminal_id
}
pub(crate) fn panes(t: &Tab) -> Vec<&Pane> {
    let mut out = vec![];
    let _ = t.layout.visit(&mut |p| {
        out.push(p);
        Ok::<(), ()>(())
    });
    out
}

fn next_approval(current: &mut Option<String>, seen: &mut Vec<String>, pending: &[&str]) {
    seen.retain(|id| pending.contains(&id.as_str()));
    if current.as_deref().is_none_or(|id| !pending.contains(&id)) {
        *current = pending
            .iter()
            .find(|id| !seen.iter().any(|s| s == **id))
            .map(|id| id.to_string());
    }
    if let Some(id) = current
        && !seen.contains(id)
    {
        seen.push(id.clone());
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FindState {
    pub open: bool,
    pub target: Option<String>,
    pub query: String,
    pub case_sensitive: bool,
    pub index: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct TabMenu {
    pub tab_id: String,
    pub pane_id: String,
    pub running: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct TermMenu {
    pub target: String,
    pub x: f32,
    pub y: f32,
}

pub struct WorkspaceView {
    pub(crate) data: Arc<DesktopState>,
    pub(crate) send: Dispatch,
    pub(crate) env: DesktopEnv,
    pub(crate) theme: ThemeTokens,
    pub(crate) system_dark: bool,
    pub(crate) last_backdrop: Option<WindowBackgroundAppearance>,
    pub(crate) security_open: bool,
    pub(crate) shell_menu_open: bool,
    pub(crate) filter_menu_open: bool,
    pub(crate) tab_menu: Option<TabMenu>,
    pub(crate) term_menu: Option<TermMenu>,
    pub(crate) approval: Option<String>,
    pub(crate) panel: Panel,
    pub(crate) prefs: Preferences,
    saved: Preferences,
    pub(crate) updates: Updates,
    pub(crate) show_right: bool,
    pub(crate) show_sidebar: bool,
    pub(crate) show_status: bool,
    pub(crate) focus: FocusHandle,
    pub(crate) ime: ImeState,
    pub(crate) shell: Shell,
    pub(crate) find: FindState,
    pub(crate) tab: String,
    pub(crate) pane: String,
    pub(crate) filter: AgentFilter,
    pub(crate) representatives: BTreeMap<String, (String, String)>,
    pub(crate) last_focus: BTreeMap<String, ReadKey>,
    pub(crate) started: Instant,
    pub(crate) animating: bool,
    pub(crate) resize_pill: Option<(String, Instant)>,
    seen: Vec<String>,
    previous: Option<(FocusReport, ReadKey)>,
    pub(crate) publication: Option<ReadKey>,
    binding: Option<u64>,
    epoch: u64,
    visible: Vec<String>,
    selected: u64,
}

impl WorkspaceView {
    pub fn new(
        send: Dispatch,
        prefs: Preferences,
        env: DesktopEnv,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        window.focus(&focus, cx);
        let system_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let theme = resolve_tokens(
            prefs.theme_mode,
            &prefs.light_theme,
            &prefs.dark_theme,
            system_dark,
        );
        let show_status = prefs.show_status_bar;
        let mut v = Self {
            seen: vec![],
            animating: false,
            send,
            env,
            prefs: prefs.clone(),
            saved: prefs,
            data: Default::default(),
            theme,
            system_dark,
            last_backdrop: None,
            security_open: false,
            shell_menu_open: false,
            filter_menu_open: false,
            tab_menu: None,
            term_menu: None,
            approval: None,
            panel: Default::default(),
            updates: Default::default(),
            show_sidebar: true,
            show_status,
            show_right: false,
            focus,
            ime: Default::default(),
            shell: Default::default(),
            find: Default::default(),
            tab: String::new(),
            pane: String::new(),
            filter: AgentFilter::All,
            representatives: Default::default(),
            last_focus: Default::default(),
            started: Instant::now(),
            resize_pill: None,
            previous: None,
            publication: None,
            binding: None,
            epoch: 0,
            visible: vec![],
            selected: 0,
        };
        v.init_shell(window, cx);
        Self::schedule_updates(cx);
        v
    }

    pub(crate) fn glass(&self) -> LayeredGlass {
        LayeredGlass::from_opacity(self.prefs.background_opacity)
    }

    pub(crate) fn refresh_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme = resolve_tokens(
            self.prefs.theme_mode,
            &self.prefs.light_theme,
            &self.prefs.dark_theme,
            self.system_dark,
        );
        let glass = self.glass();
        sync_ely_theme(self.theme, glass, cx);
        let desired = resolve_window_background(
            self.prefs.background_opacity,
            self.prefs.background_blur,
            self.prefs.backdrop,
            self.env.supports_mica,
        );
        if self.last_backdrop != Some(desired) {
            self.last_backdrop = Some(desired);
            window.set_background_appearance(desired);
        }
        self.show_status = self.prefs.show_status_bar;
        cx.notify();
    }

    pub(crate) fn resolve_start_dir(&self, for_split: bool) -> PathBuf {
        let active_cwd = self.active_target().and_then(|id| {
            let meta = &self.data.metadata[id.as_str()];
            if meta["remote"] == true {
                return None;
            }
            meta["cwd"]
                .as_str()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && p.is_dir())
        });
        if for_split {
            return active_cwd.unwrap_or_else(|| self.env.home_dir.clone());
        }
        match self.prefs.start_dir_mode {
            StartDirMode::Home => self.env.home_dir.clone(),
            StartDirMode::ActiveCwd => active_cwd.unwrap_or_else(|| self.env.home_dir.clone()),
            StartDirMode::Custom => {
                let p = PathBuf::from(self.prefs.custom_start_dir.trim());
                if p.is_absolute() && p.is_dir() {
                    p
                } else {
                    self.env.home_dir.clone()
                }
            }
        }
    }

    pub(crate) fn resolve_shell_argv(&self, shell_id: Option<&str>) -> Vec<String> {
        let target_id = shell_id.unwrap_or(self.prefs.default_shell_id.as_str());
        if !target_id.is_empty()
            && let Some(shell) = self.env.shells.iter().find(|s| s.id == target_id)
        {
            return shell.argv.clone();
        }
        Vec::new()
    }

    pub fn apply(&mut self, data: Arc<DesktopState>, cx: &mut Context<Self>) {
        self.alerts(&data, cx);
        self.data = data;
        let pending = self.data.access["approvals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["decision"] == "pending")
            .filter_map(|a| a["approval_id"].as_str())
            .collect::<Vec<_>>();
        next_approval(&mut self.approval, &mut self.seen, &pending);
        self.last_focus
            .retain(|id, _| self.data.workspace.tabs.iter().any(|t| t.id == *id));
        self.representatives
            .retain(|id, _| self.data.workspace.tabs.iter().any(|t| t.id == *id));
        if let Some((serial, id)) = &self.data.selection
            && *serial > self.selected
        {
            self.selected = *serial;
            if let Some((tab, pane)) = self.data.workspace.tabs.iter().find_map(|t| {
                panes(t)
                    .into_iter()
                    .find(|p| terminal(p) == id)
                    .map(|p| (t.id.clone(), p.id.clone()))
            }) {
                self.publication = None;
                self.tab = tab;
                self.pane = pane;
            }
        }
        if let Some(tab) = self
            .data
            .workspace
            .tabs
            .iter()
            .find(|t| t.id == self.tab)
            .or_else(|| self.data.workspace.tabs.first())
        {
            self.tab.clone_from(&tab.id);
            let list = panes(tab);
            if !list.iter().any(|p| p.id == self.pane)
                && let Some(p) = list.first()
            {
                self.pane.clone_from(&p.id);
            }
        } else {
            self.tab.clear();
            self.pane.clear();
        }
        cx.notify();
    }

    pub(crate) fn active_target(&self) -> Option<String> {
        let tab = self.data.workspace.tabs.iter().find(|t| t.id == self.tab)?;
        panes(tab)
            .into_iter()
            .find(|p| p.id == self.pane)
            .map(|p| terminal(p).clone())
    }
    pub(crate) fn active_frame(&self) -> Option<Arc<Frame>> {
        self.data.frames.get(&self.active_target()?).cloned()
    }
    pub(crate) fn dismiss_popups(&mut self) {
        self.shell_menu_open = false;
        self.filter_menu_open = false;
        self.tab_menu = None;
        self.term_menu = None;
    }
    pub(crate) fn select(&mut self, tab: String, pane: String, cx: &mut Context<Self>) {
        self.publication = None;
        self.tab = tab;
        self.pane = pane;
        self.dismiss_popups();
        if self.shell.narrow() {
            self.show_sidebar = false;
        }
        cx.notify();
    }

    pub(crate) fn close_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        let Some(tab) = self.data.workspace.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        let list = panes(tab);
        if list.len() == 1 {
            let p = list[0];
            let target = terminal(p);
            let running = self.data.metadata[target.as_str()]["running"] == true;
            let revision = self.data.workspace.layout_rev;
            if running {
                self.shell.confirm_pane(p.id.clone(), revision);
                cx.notify();
            } else {
                self.send
                    .send(Command::Action(loom_protocol::Action::PaneClose {
                        target: p.id.clone(),
                        terminate: false,
                        expected_layout_rev: revision,
                    }));
            }
        } else {
            self.send
                .send(Command::Action(loom_protocol::Action::TabDetach {
                    target: tab_id,
                    expected_layout_rev: self.data.workspace.layout_rev,
                }));
        }
    }

    pub(crate) fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ime.begin_frame(window);
        self.animating =
            window.is_window_active() && window.is_visible() && !self.prefs.reduced_motion;
        if self.saved != self.prefs {
            self.saved = self.prefs.clone();
            self.send.send(Command::Preferences(self.saved.clone()));
            self.refresh_theme(window, cx);
        }
        let target = self.active_target();
        let binding = self.active_frame().map(|f| f.binding_epoch);
        let rebound = binding != self.binding;
        self.binding = binding;
        let presented = target.as_ref().map(|id| {
            let sessions = self.data.agents.iter().filter(|r| r.terminal_id == *id);
            let selected = self
                .publication
                .as_ref()
                .and_then(|key| sessions.clone().find(|r| r.read_key() == *key));
            selected
                .or_else(|| sessions.max_by_key(|r| (r.updated_at, r.published_epoch)))
                .map_or_else(
                    || ReadKey {
                        terminal_id: id.clone(),
                        session_id: String::new(),
                        published_epoch: 0,
                    },
                    |r| r.read_key(),
                )
        });
        let mut report = FocusReport {
            gui_lease_id: self.data.gui_lease_id.clone(),
            window_id: "main".into(),
            tab_id: Some(self.tab.clone()),
            pane_id: Some(self.pane.clone()),
            window_focused: window.is_window_active()
                && window.is_visible()
                && self.focus.is_focused(window),
            modal_occluded: self.blocked(),
            surface_ready: self.active_frame().is_some(),
            focus_epoch: 0,
        };
        let changed = rebound
            || match (&self.previous, &presented) {
                (Some((old, key)), Some(now)) => *old != report || key != now,
                (None, None) => false,
                _ => true,
            };
        if changed
            && let Some((mut old, key)) = self.previous.take()
            && target.as_ref() != Some(&key.terminal_id)
        {
            self.epoch += 1;
            old.window_focused = false;
            old.focus_epoch = self.epoch;
            self.send.send(Command::Focus(old, key));
        }
        let visible = self
            .data
            .workspace
            .tabs
            .iter()
            .find(|t| t.id == self.tab)
            .into_iter()
            .flat_map(panes)
            .filter(|p| self.shell.zoom.as_ref().is_none_or(|id| *id == p.id))
            .map(|p| terminal(p).clone())
            .collect::<Vec<_>>();
        if visible != self.visible {
            self.visible = visible.clone();
            self.send.send(Command::Visible(visible));
        }
        if changed && let Some(key) = presented {
            self.previous = Some((report.clone(), key.clone()));
            self.epoch += 1;
            report.focus_epoch = self.epoch;
            if !report.window_focused || report.modal_occluded || !report.surface_ready {
                self.send.send(Command::Focus(report, key));
                return;
            }
            self.last_focus.insert(self.tab.clone(), key.clone());
            let view = cx.weak_entity();
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |v, _| {
                    if v.epoch == report.focus_epoch
                        && v.active_target().as_ref() == Some(&key.terminal_id)
                        && v.active_frame().map(|f| f.binding_epoch) == binding
                        && !v.blocked()
                        && window.is_window_active()
                        && window.is_visible()
                        && v.focus.is_focused(window)
                    {
                        v.send.send(Command::Focus(report, key));
                    }
                });
            });
        }
    }
}

#[test]
fn queued_requests_open_in_turn_without_reopening_deferred_requests() {
    let mut seen = Vec::new();
    let mut current = None;
    next_approval(&mut current, &mut seen, &["a"]);
    next_approval(&mut current, &mut seen, &["a", "b"]);
    assert_eq!(current.take().as_deref(), Some("a"));
    next_approval(&mut current, &mut seen, &["a", "b"]);
    assert_eq!(current.take().as_deref(), Some("b"));
    next_approval(&mut current, &mut seen, &["a"]);
    assert!(current.is_none());
    next_approval(&mut current, &mut seen, &[]);
    assert!(seen.is_empty());
}
