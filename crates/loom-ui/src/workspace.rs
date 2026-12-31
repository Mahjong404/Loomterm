use crate::{
    Command, DesktopEnv, DesktopState, Dispatch, Frame, Preferences, ThemeTokens,
    readonly_panel::Panel,
    settings::Updates,
    shell::Shell,
    terminal_canvas::ImeState,
    theme::{
        LayeredGlass, StartDirMode, resolve_tokens, resolve_window_background, sync_ely_locale,
        sync_ely_theme,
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

fn temporary_notice(message: &str, ready: bool) -> bool {
    ready
        && !message.contains("desktop_preferences")
        && matches!(
            message.split_once(" · ").map(|v| v.0),
            Some("Busy" | "WaitTimeout" | "NotFound" | "ControlRevoked")
        )
}

#[test]
fn only_transient_live_errors_use_the_expiring_notice() {
    assert!(temporary_notice("Busy · occupied", true));
    assert!(!temporary_notice("Busy · desktop_preferences", true));
    assert!(!temporary_notice(
        "ControlRevoked · control_disconnected",
        false
    ));
    assert!(!temporary_notice("AccessDenied · focus_binding", true));
}

fn animate_status(visible: bool, reduced: bool, main_active: bool, settings_active: bool) -> bool {
    visible && !reduced && (main_active || settings_active)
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
    pub opened_at: Option<Instant>,
    pub input: Option<gpui::Entity<ely_gpui_component::forms::TextInput>>,
}

#[derive(Clone, Debug)]
pub(crate) struct TabMenu {
    pub tab_id: String,
    pub pane_id: String,
    pub cwd: Option<String>,
    pub running: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct FileMenu {
    pub path: PathBuf,
    pub relative: String,
    pub is_dir: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SidebarGroupMode {
    #[default]
    Repo,
    Flat,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SidebarSortMode {
    #[default]
    Recent,
    Name,
    Priority,
}

#[derive(Clone, Debug)]
pub(crate) struct TermMenu {
    pub tab_id: String,
    pub pane_id: String,
    pub target: String,
    pub layout_rev: u64,
    pub running: bool,
    pub title: String,
    pub cwd: String,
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
    pub(crate) choosing_folder: bool,
    pub(crate) filter_menu: crate::sidebar::FilterMenuState,
    pub(crate) tab_menu: Option<TabMenu>,
    pub(crate) term_menu: Option<TermMenu>,
    pub(crate) file_menu: Option<FileMenu>,
    pub(crate) approval: Option<String>,
    pub(crate) panel: Panel,
    pub(crate) prefs: Preferences,
    saved: Preferences,
    pub(crate) prefs_save_failed: bool,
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
    pub(crate) group_mode: SidebarGroupMode,
    pub(crate) sort_mode: SidebarSortMode,
    pub(crate) pasting_target: Option<(String, Instant)>,
    pub(crate) last_keystroke: Instant,
    pub(crate) representatives: BTreeMap<String, (String, String)>,
    pub(crate) age_timer: Option<(Instant, gpui::Task<()>)>,
    pub(crate) next_age_tick: Option<Instant>,
    pub(crate) agent_since: BTreeMap<String, crate::agent_status::Transition>,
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
            prefs_save_failed: false,
            data: Default::default(),
            theme,
            system_dark,
            last_backdrop: None,
            security_open: false,
            shell_menu_open: false,
            choosing_folder: false,
            filter_menu: Default::default(),
            tab_menu: None,
            term_menu: None,
            file_menu: None,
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
            group_mode: SidebarGroupMode::Repo,
            sort_mode: SidebarSortMode::Recent,
            pasting_target: None,
            last_keystroke: Instant::now(),
            representatives: Default::default(),
            age_timer: None,
            next_age_tick: None,
            agent_since: Default::default(),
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
        LayeredGlass::from_opacity_for(self.prefs.background_opacity, self.theme.is_dark)
    }

    pub(crate) fn refresh_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme = resolve_tokens(
            self.prefs.theme_mode,
            &self.prefs.light_theme,
            &self.prefs.dark_theme,
            self.system_dark,
        );
        let glass = self.glass();
        sync_ely_locale(self.prefs.chinese, cx);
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

    pub(crate) fn resolve_start_dir_for(
        &self,
        target_pane: Option<&str>,
        for_split: bool,
    ) -> PathBuf {
        let pane_target = target_pane
            .and_then(|pid| {
                self.data
                    .workspace
                    .tabs
                    .iter()
                    .flat_map(panes)
                    .find(|p| p.id == pid)
                    .map(|p| terminal(p).clone())
            })
            .or_else(|| self.active_target());
        let active_cwd = pane_target.and_then(|id| {
            let meta = &self.data.metadata[id.as_str()];
            if meta["remote"] == true {
                return None;
            }
            meta["cwd"]
                .as_str()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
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
        if target_id.is_empty() || target_id == "system-default" {
            // Empty argv delegates to the hosting provider's system default shell
            // and preserves shell integration (CWD / OSC 133 reporting).
            return Vec::new();
        }
        // Always honor an explicitly chosen shell's argv rather than assuming
        // `env.shells.first()` matches the host's default login shell.
        if let Some(shell) = self.env.shells.iter().find(|s| s.id == target_id) {
            return shell.argv.clone();
        }
        Vec::new()
    }

    pub(crate) fn pane_matches(&self, pane_id: &str, terminal_id: &str) -> bool {
        self.data
            .workspace
            .tabs
            .iter()
            .flat_map(panes)
            .any(|p| p.id == pane_id && terminal(p) == terminal_id)
    }

    pub(crate) fn popup_open(&self) -> bool {
        self.shell_menu_open
            || self.filter_menu.open
            || self.tab_menu.is_some()
            || self.term_menu.is_some()
            || self.file_menu.is_some()
    }

    pub(crate) fn validate_zoom(&mut self) {
        let valid = self.shell.zoom.as_ref().is_some_and(|z| {
            self.data
                .workspace
                .tabs
                .iter()
                .find(|t| t.id == self.tab)
                .is_some_and(|t| panes(t).iter().any(|p| p.id == *z))
        });
        if !valid {
            self.shell.zoom = None;
        }
    }

    pub(crate) fn reset_target_ephemera(&mut self) {
        let old_find_target = self.find.target.take();
        let old_find_case = self.find.case_sensitive;
        if self.find.open || old_find_target.is_some() {
            self.find.open = false;
            self.find.index = 0;
            if let Some(target) = old_find_target {
                self.send.send(Command::Search {
                    target: target.clone(),
                    query: String::new(),
                    case_sensitive: old_find_case,
                    index: None,
                });
                Arc::make_mut(&mut self.data).search.remove(&target);
            }
        }
        self.ime.selection = None;
        self.ime.stale_selection = None;
        self.ime.stop_drag_selection();
        self.ime.clear_preedit();
        self.ime.hovered_url = None;
        self.pasting_target = None;
        self.shell.clear_drags();
        self.dismiss_popups();
    }

    pub fn apply(&mut self, data: Arc<DesktopState>, cx: &mut Context<Self>) {
        let prev_tab = self.tab.clone();
        let prev_pane = self.pane.clone();
        let prefs_failed = data
            .error
            .as_deref()
            .is_some_and(|e| e.contains("desktop_preferences"));
        if prefs_failed {
            self.prefs_save_failed = true;
        }
        if data.error != self.data.error || data.error_sequence != self.data.error_sequence {
            self.shell.error_hidden = false;
            if let Some(message) = data.error.as_deref()
                && temporary_notice(message, data.status["state"] == "ready")
            {
                self.shell.error_hidden = true;
                self.shell.show_toast(message);
            }
        }
        self.alerts(&data, cx);
        for frame in data.frames.values() {
            self.ime.update_history_notice(frame, cx);
        }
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
        self.agent_since
            .retain(|id, _| self.data.workspace.tabs.iter().any(|t| t.id == *id));
        self.shell.prune_tabs(&self.data.workspace.tabs);
        // Clear stale paste indicator if active/pasted target lost control or disappeared.
        if let Some((pt, _)) = &self.pasting_target
            && !self.data.frames.get(pt).is_some_and(|f| f.control)
        {
            self.pasting_target = None;
        }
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
        if self.tab != prev_tab || self.pane != prev_pane {
            self.reset_target_ephemera();
        }
        self.validate_zoom();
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
        self.filter_menu.close();
        self.tab_menu = None;
        self.term_menu = None;
        self.file_menu = None;
    }
    pub(crate) fn select(&mut self, tab: String, pane: String, cx: &mut Context<Self>) {
        if self.tab != tab || self.pane != pane {
            self.reset_target_ephemera();
            self.validate_zoom();
        }
        self.publication = None;
        self.tab = tab;
        self.pane = pane;
        self.validate_zoom();
        self.dismiss_popups();
        if self.shell.narrow() {
            self.show_sidebar = false;
        }
        cx.notify();
    }

    /// Selects the clicked pane when starting a text selection without wiping
    /// the brand-new selection that `terminal_canvas` just initialized.
    pub(crate) fn focus_pane_for_selection(
        &mut self,
        tab: String,
        pane: String,
        cx: &mut Context<Self>,
    ) {
        if self.tab != tab || self.pane != pane {
            let old_find_target = self.find.target.take();
            if self.find.open || old_find_target.is_some() {
                self.find.open = false;
                self.find.opened_at = None;
                self.find.index = 0;
                if let Some(target) = old_find_target {
                    self.send.send(Command::Search {
                        target: target.clone(),
                        query: String::new(),
                        case_sensitive: self.find.case_sensitive,
                        index: None,
                    });
                    Arc::make_mut(&mut self.data).search.remove(&target);
                }
            }
            self.ime.clear_preedit();
            self.ime.hovered_url = None;
            self.pasting_target = None;
            self.shell.clear_drags();
            self.publication = None;
            self.tab = tab;
            self.pane = pane;
            self.validate_zoom();
        }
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
            let meta = &self.data.metadata[target.as_str()];
            let running = meta["running"] == true;
            let revision = self.data.workspace.layout_rev;
            if running {
                let title = crate::sidebar::resolve_display_title(
                    meta["title"].as_str(),
                    meta["cwd"].as_str(),
                    target,
                )
                .unwrap_or_default();
                let cwd = meta["cwd"].as_str().unwrap_or("").to_owned();
                self.shell
                    .confirm_pane_named(p.id.clone(), revision, title, cwd);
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

    pub(crate) fn retry_save_prefs(&mut self) {
        self.prefs_save_failed = false;
        self.saved = self.prefs.clone();
        self.send.send(Command::Preferences(self.saved.clone()));
    }

    pub(crate) fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ime.begin_frame(window);
        // The independent settings window can cover part of the workspace.
        // Keep visible indicators moving without granting terminal focus.
        let main_active = window.is_window_active();
        let settings_active = !main_active
            && cx
                .active_window()
                .is_some_and(|w| w.downcast::<crate::SettingsWindow>().is_some());
        self.animating = animate_status(
            window.is_visible(),
            self.prefs.reduced_motion || cx.reduce_motion(),
            main_active,
            settings_active,
        );
        if self.saved != self.prefs {
            self.saved = self.prefs.clone();
            self.prefs_save_failed = false;
            self.send.send(Command::Preferences(self.saved.clone()));
            self.refresh_theme(window, cx);
        }
        let target = self.active_target();
        let binding = self.active_frame().map(|f| f.binding_epoch);
        let rebound = binding != self.binding;
        if rebound {
            self.pasting_target = None;
        }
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
        let occluded = self.blocked() || self.popup_open();
        let mut report = FocusReport {
            gui_lease_id: self.data.gui_lease_id.clone(),
            window_id: "main".into(),
            tab_id: Some(self.tab.clone()),
            pane_id: Some(self.pane.clone()),
            window_focused: window.is_window_active()
                && window.is_visible()
                && self.focus.is_focused(window),
            modal_occluded: occluded,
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
                        && !v.popup_open()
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

pub(crate) fn format_lock_label(target: &str, meta: &serde_json::Value) -> String {
    let short = if target.len() > 8 {
        &target[target.len() - 8..]
    } else {
        target
    };
    let title = meta["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("terminal");
    let cwd = meta["cwd"].as_str().unwrap_or("");
    if cwd.is_empty() {
        format!("{short} · {title}")
    } else {
        format!("{short} · {title} · {cwd}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_status_keeps_moving_while_settings_has_focus() {
        assert!(animate_status(true, false, true, false));
        assert!(animate_status(true, false, false, true));
        assert!(!animate_status(false, false, false, true));
        assert!(!animate_status(true, true, false, true));
        assert!(!animate_status(true, false, false, false));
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

    #[test]
    fn lock_labels_distinguish_identical_titles_by_short_id_and_cwd() {
        let meta = serde_json::json!({"title": "PowerShell", "cwd": "C:/repo"});
        let a = format_lock_label("term-00001111aaaa", &meta);
        let b = format_lock_label("term-00002222bbbb", &meta);
        assert_ne!(a, b);
        assert!(a.contains("1111aaaa"));
        assert!(b.contains("2222bbbb"));
        assert!(a.contains("PowerShell"));
        assert!(a.contains("C:/repo"));
    }

    #[test]
    fn resolve_shell_argv_does_not_assume_first_shell_is_system_default() {
        let shells = [
            crate::ShellOption {
                id: "zsh".into(),
                name: "zsh".into(),
                argv: vec!["/bin/zsh".into(), "-l".into()],
            },
            crate::ShellOption {
                id: "bash".into(),
                name: "bash".into(),
                argv: vec!["/bin/bash".into(), "-l".into()],
            },
        ];
        let resolve = |default_id: &str, picked: Option<&str>| -> Vec<String> {
            let target_id = picked.unwrap_or(default_id);
            if target_id.is_empty() || target_id == "system-default" {
                return Vec::new();
            }
            shells
                .iter()
                .find(|s| s.id == target_id)
                .map(|s| s.argv.clone())
                .unwrap_or_default()
        };
        assert_eq!(resolve("", None), Vec::<String>::new());
        assert_eq!(resolve("system-default", None), Vec::<String>::new());
        assert_eq!(
            resolve("zsh", None),
            vec!["/bin/zsh".to_owned(), "-l".to_owned()]
        );
        assert_eq!(
            resolve("", Some("zsh")),
            vec!["/bin/zsh".to_owned(), "-l".to_owned()]
        );
    }
}
