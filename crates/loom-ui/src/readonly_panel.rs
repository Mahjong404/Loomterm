//! Headerless multi-level Files / Git tree panel inspired by sticky scroll,
//! on-demand indent guides, and 240ms smooth expand/collapse. No top chrome,
//! no button group, and no right-side copy buttons — drag rows directly into
//! any terminal to insert the escaped path, or right-click for actions.
use crate::{
    Command, WorkspaceView,
    i18n::Key,
    ui_tokens::{
        POPOVER_MS, RADIUS_BADGE, TEXT_SM, clamp_popup_pos, ease_out_cubic, menu_item,
        popover_surface, spring_soft,
    },
    workspace::FileMenu,
};
use ely_gpui_component::{
    primitives::{Icon, IconName},
    theme::IconSize,
};
use gpui::{
    Animation, AnimationExt, AnyElement, AppContext, ClipboardItem, Context, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, rgb, rgba,
};
use loom_protocol::Action;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    time::Duration,
};

mod icons;
mod tree;

use icons::entry_icon;
use tree::{
    MAX_STICKY_DEPTH, ROW_HEIGHT, TreeEntry, TreeRow, build_git_tree, flatten_tree,
    sticky_ancestors,
};

/// Drag payload carrying a filesystem path from the Files/Git tree to a terminal pane.
#[derive(Clone, Debug)]
pub(crate) struct DragPath(pub PathBuf);

impl Render for DragPath {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .0
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("path")
            .to_owned();
        div()
            .px_2p5()
            .py_1()
            .rounded(px(RADIUS_BADGE))
            .bg(rgba(0x1B1D24E6))
            .border_1()
            .border_color(rgba(0xFFFFFF2A))
            .text_size(px(TEXT_SM))
            .text_color(rgb(0xE6E7EB))
            .shadow_md()
            .child(name)
    }
}

const MAX_ROOT_CACHE: usize = 8;

#[derive(Clone)]
struct CachedRoot {
    repo_root: Option<PathBuf>,
    branch: Option<String>,
    truncated: bool,
    unassociated: bool,
    cache: BTreeMap<PathBuf, Vec<TreeEntry>>,
    dir_truncated: BTreeSet<PathBuf>,
    expanded: BTreeSet<PathBuf>,
}

#[derive(Default)]
pub(crate) struct Panel {
    target: Option<String>,
    pub(crate) git: bool,
    cwd: Option<PathBuf>,
    repo_root: Option<PathBuf>,
    branch: Option<String>,
    truncated: bool,
    unassociated: bool,
    request_path: Option<PathBuf>,
    pending_queue: VecDeque<PathBuf>,
    generation: u64,
    last_ingested: u64,
    cache: BTreeMap<PathBuf, Vec<TreeEntry>>,
    dir_errors: BTreeMap<PathBuf, String>,
    dir_truncated: BTreeSet<PathBuf>,
    expanded: BTreeSet<PathBuf>,
    root_lru: VecDeque<(bool, PathBuf, CachedRoot)>,
    toggle_epoch: u64,
    last_toggled: Option<PathBuf>,
    scroll: ScrollHandle,
}

impl Panel {
    fn display_root(&self) -> Option<&PathBuf> {
        if self.git {
            self.repo_root.as_ref().or(self.cwd.as_ref())
        } else {
            self.cwd.as_ref()
        }
    }

    fn matches(&self, page: &Value) -> bool {
        page["generation"].as_u64() == Some(self.generation)
            && self
                .request_path
                .as_deref()
                .is_some_and(|path| page["path"].as_str().is_some_and(|s| Path::new(s) == path))
    }

    fn query(&mut self, path: PathBuf) -> Option<Action> {
        let base = self.cwd.as_ref()?;
        if !self.git && !path.starts_with(base) {
            return None;
        }
        self.request_path = Some(path.clone());
        self.generation = self.generation.checked_add(1)?;
        let generation = self.generation;
        Some(if self.git {
            Action::GitStatus { path, generation }
        } else {
            Action::FilesList {
                path,
                root: base.clone(),
                generation,
            }
        })
    }

    fn enqueue_dir(&mut self, path: PathBuf) {
        if self.request_path.as_ref() == Some(&path) || self.pending_queue.contains(&path) {
            return;
        }
        self.pending_queue.push_back(path);
    }

    fn take_next_queued(&mut self) -> Option<Action> {
        let next = self.pending_queue.pop_front()?;
        self.query(next)
    }

    fn ingest(&mut self, page: &Value) -> Option<Action> {
        if !self.matches(page) || page["pending"] == true || self.last_ingested == self.generation {
            return None;
        }
        let cwd = self.cwd.clone()?;
        let path = self.request_path.clone()?;
        self.last_ingested = self.generation;
        if !page["error"].is_null() {
            let reason = page["error"].as_str().unwrap_or("error").to_owned();
            self.dir_errors.insert(path, reason);
            self.request_path = None;
            return self.take_next_queued();
        }
        self.dir_errors.remove(&path);
        let is_truncated = page["truncated"] == true;
        self.truncated = is_truncated;
        if is_truncated {
            self.dir_truncated.insert(path.clone());
        } else {
            self.dir_truncated.remove(&path);
        }
        if self.git {
            if page["unassociated"] == true {
                self.unassociated = true;
                self.repo_root = None;
                self.branch = None;
                self.cache.clear();
                self.request_path = None;
                return None;
            }
            self.unassociated = false;
            // Git status paths are relative to the repository root reported in `page["root"]`.
            let repo_root = page["root"]
                .as_str()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| cwd.clone());
            self.repo_root = Some(repo_root.clone());
            self.branch = page["branch"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if let Some(changes) = page["changes"].as_array() {
                let (cache, expanded) = build_git_tree(&repo_root, changes);
                self.cache = cache;
                self.expanded = expanded;
            }
            self.request_path = None;
            return None;
        }
        if let Some(items) = page["entries"].as_array() {
            let entries = items
                .iter()
                .filter_map(|item| {
                    let name = item["name"].as_str()?;
                    let is_dir = item["directory"] == true;
                    let full = path.join(name);
                    let rel = full
                        .strip_prefix(&cwd)
                        .unwrap_or(&full)
                        .display()
                        .to_string()
                        .replace('\\', "/");
                    Some(TreeEntry {
                        name: name.to_owned(),
                        path: full,
                        relative: rel,
                        is_dir,
                        git_status: None,
                    })
                })
                .collect();
            self.cache.insert(path, entries);
        }
        self.request_path = None;
        self.take_next_queued()
    }

    fn reset_for_refresh(&mut self, refresh_dir: &Path) {
        let to_reload: Vec<PathBuf> = if self.git {
            Vec::new()
        } else {
            self.expanded
                .iter()
                .filter(|p| p.starts_with(refresh_dir) && *p != refresh_dir)
                .cloned()
                .collect()
        };
        self.cache.clear();
        self.dir_errors.clear();
        self.dir_truncated.clear();
        self.pending_queue.clear();
        // Clear in-flight path and bump generation so an in-flight directory A
        // is not skipped by enqueue_dir and stale replies cannot land.
        self.request_path = None;
        self.generation = self.generation.wrapping_add(1);
        for dir in to_reload {
            self.enqueue_dir(dir);
        }
    }

    fn stash_current_root(&mut self) {
        let Some(cwd) = self.cwd.clone() else {
            return;
        };
        if self.cache.is_empty() && !self.unassociated {
            return;
        }
        let key_git = self.git;
        self.root_lru
            .retain(|(g, p, _)| !(*g == key_git && *p == cwd));
        self.root_lru.push_back((
            key_git,
            cwd,
            CachedRoot {
                repo_root: self.repo_root.clone(),
                branch: self.branch.clone(),
                truncated: self.truncated,
                unassociated: self.unassociated,
                cache: self.cache.clone(),
                dir_truncated: self.dir_truncated.clone(),
                expanded: self.expanded.clone(),
            },
        ));
        while self.root_lru.len() > MAX_ROOT_CACHE {
            self.root_lru.pop_front();
        }
    }

    fn restore_cached_root(&mut self, git: bool, cwd: &Path) -> bool {
        let Some(idx) = self
            .root_lru
            .iter()
            .position(|(g, p, _)| *g == git && p == cwd)
        else {
            return false;
        };
        let entry = self.root_lru.remove(idx).expect("checked index");
        let snap = entry.2.clone();
        self.repo_root = snap.repo_root;
        self.branch = snap.branch;
        self.truncated = snap.truncated;
        self.unassociated = snap.unassociated;
        self.cache = snap.cache;
        self.dir_truncated = snap.dir_truncated;
        self.expanded = snap.expanded;
        self.root_lru.push_back(entry);
        true
    }

    fn should_resync(&self, _target: &Option<String>, cwd: &Option<PathBuf>) -> bool {
        self.cwd != *cwd || (self.cwd.is_none() && cwd.is_some())
    }
}

fn git_status_color(status: &str, theme: crate::ThemeTokens) -> u32 {
    // Conflict states take precedence over add/delete (`AU`, `UA`, `AA`, `DD`, `UU`).
    if status.contains('U') || matches!(status, "AA" | "DD") {
        theme.state_error
    } else if status == "??" || status.contains('A') {
        theme.state_done
    } else if status.contains('D') {
        theme.state_error
    } else {
        theme.state_blocked
    }
}

impl WorkspaceView {
    pub(crate) fn open_panel(&mut self, git: bool) {
        self.close_panel();
        self.show_right = true;
        self.panel.git = git;
        self.sync_panel();
    }

    pub(crate) fn close_panel(&mut self) {
        self.show_right = false;
        self.file_menu = None;
        if self.panel.request_path.is_some() {
            self.send.send(Command::Action(Action::PanelCancel {
                generation: self.panel.generation,
            }));
        }
        self.panel.stash_current_root();
        let root_lru = std::mem::take(&mut self.panel.root_lru);
        let generation = self.panel.generation;
        self.panel = Panel {
            generation,
            root_lru,
            ..Default::default()
        };
    }

    fn fetch_dir(&mut self, path: PathBuf, page_pending: bool) {
        if !self.panel.git && page_pending && self.panel.request_path.is_some() {
            self.panel.enqueue_dir(path);
            return;
        }
        if let Some(query) = self.panel.query(path) {
            self.send.send(Command::Action(query));
        }
    }

    pub(crate) fn sync_panel(&mut self) {
        if !self.show_right {
            return;
        }
        let target = self.active_target();
        let cwd = target.as_ref().and_then(|id| {
            let meta = &self.data.metadata[id.as_str()];
            if meta["remote"] != false || meta["running"] != true {
                return None;
            }
            meta["cwd"]
                .as_str()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        });
        // Keep the existing tree untouched with zero reload when switching panes in the same CWD.
        if !self.panel.should_resync(&target, &cwd) {
            self.panel.target = target;
            return;
        }
        let git = self.panel.git;
        self.close_panel();
        self.show_right = true;
        self.panel.target = target;
        self.panel.git = git;
        self.panel.cwd = cwd.clone();
        if let Some(path) = cwd {
            let _ = self.panel.restore_cached_root(git, &path);
            self.panel.expanded.insert(path.clone());
            // Silently refresh in background even on cache hit so changes show up promptly.
            self.fetch_dir(path, false);
        }
    }

    fn toggle_tree_dir(&mut self, path: PathBuf) {
        self.panel.toggle_epoch = self.panel.toggle_epoch.wrapping_add(1);
        self.panel.last_toggled = Some(path.clone());
        if self.panel.expanded.contains(&path) {
            self.panel.expanded.remove(&path);
        } else {
            self.panel.expanded.insert(path.clone());
            if !self.panel.git && !self.panel.cache.contains_key(&path) {
                let busy =
                    self.data.panel["pending"] == true || !self.panel.matches(&self.data.panel);
                self.fetch_dir(path, busy);
            }
        }
    }

    fn tree_row_element(
        &self,
        row: &TreeRow,
        sticky: bool,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let glass = self.glass();
        let (icon_name, icon_color) =
            entry_icon(&row.entry.path, row.entry.is_dir, row.expanded, theme);
        let indent = if sticky {
            8.0 + row.depth as f32 * 12.0
        } else {
            6.0 + row.depth as f32 * 14.0
        };
        let drag_path = row.entry.path.clone();
        let click_path = row.entry.path.clone();
        let menu_path = row.entry.path.clone();
        let menu_rel = row.entry.relative.clone();
        let is_dir = row.entry.is_dir;
        let git_color = row
            .entry
            .git_status
            .as_deref()
            .map(|s| git_status_color(s, theme));
        let ui_fs = self.prefs.ui_font_size;
        let row_h = (ui_fs * 1.9).round().max(ROW_HEIGHT);
        let el = div()
            .id((if sticky { "sticky-row" } else { "tree-row" }, index))
            .relative()
            .w_full()
            .h(px(row_h))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(indent))
            .pr_2()
            .rounded(px(RADIUS_BADGE))
            .cursor_pointer()
            .text_size(px(ui_fs))
            .hover(move |s| s.bg(glass.hover_overlay(theme)))
            // On-demand indent guides: faint line at active depth; all lines brighten on tree hover.
            .when(!sticky && row.depth > 0, |d| {
                let guide_color = if theme.is_dark {
                    rgba(0xFFFFFF12)
                } else {
                    rgba(0x181C2612)
                };
                let lit_color = if theme.is_dark {
                    rgba(0x6E9BF270)
                } else {
                    rgba(0x2563EB60)
                };
                d.children((0..row.depth).map(|lvl| {
                    let gx = 12.0 + lvl as f32 * 14.0;
                    div()
                        .absolute()
                        .left(px(gx))
                        .top_0()
                        .bottom_0()
                        .w(px(1.))
                        .bg(if lvl + 1 == row.depth {
                            guide_color
                        } else {
                            rgba(0x00000000)
                        })
                        .group_hover("tree-panel", move |s| s.bg(lit_color))
                }))
            })
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(is_dir, |d| {
                        d.child(
                            Icon::new(if row.expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(IconSize::Xs)
                            .color(rgb(theme.text_secondary)),
                        )
                    }),
            )
            .child(
                Icon::new(icon_name)
                    .size(IconSize::Sm)
                    .color(rgb(icon_color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(git_color.unwrap_or(theme.text_primary)))
                    .child(row.entry.name.clone()),
            )
            .when_some(row.entry.git_status.clone(), |d, st| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(git_color.unwrap_or(theme.text_secondary)))
                        .child(st),
                )
            })
            .on_drag(DragPath(drag_path), |drag, _, _, cx| {
                cx.new(|_| drag.clone())
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_dir {
                    this.toggle_tree_dir(click_path.clone());
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.dismiss_popups();
                    this.file_menu = Some(FileMenu {
                        path: menu_path.clone(),
                        relative: menu_rel.clone(),
                        is_dir,
                        x: f32::from(e.position.x),
                        y: f32::from(e.position.y),
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            );

        if !sticky
            && !self.prefs.reduced_motion
            && row.ancestors.iter().any(|_| {
                self.panel
                    .last_toggled
                    .as_deref()
                    .is_some_and(|p| row.entry.path.starts_with(p) && row.entry.path != p)
            })
        {
            el.with_animation(
                ("tree-expand", self.panel.toggle_epoch ^ index as u64),
                Animation::new(Duration::from_millis(240)),
                |d, t| {
                    let e = ease_out_cubic(t);
                    d.opacity(e).mt(px(-4.0 * (1.0 - e)))
                },
            )
            .into_any_element()
        } else {
            el.into_any_element()
        }
    }

    pub(crate) fn readonly_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let glass = self.glass();
        let page = self.data.panel.clone();
        if let Some(next_action) = self.panel.ingest(&page) {
            self.send.send(Command::Action(next_action));
        }

        let Some(root) = self.panel.display_root().cloned() else {
            return div()
                .size_full()
                .p_3()
                .text_size(px(TEXT_SM))
                .text_color(rgb(theme.text_secondary))
                .child(self.tr(Key::NoLocalDirectoryAvailable))
                .into_any_element();
        };
        let wrap_right_click = |inner: gpui::Div, menu_root: PathBuf, cx: &mut Context<Self>| {
            inner
                .id("tree-panel-root")
                .group("tree-panel")
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        this.dismiss_popups();
                        this.file_menu = Some(FileMenu {
                            path: menu_root.clone(),
                            relative: ".".into(),
                            is_dir: true,
                            x: f32::from(e.position.x),
                            y: f32::from(e.position.y),
                        });
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
        };
        let pending = !self.panel.matches(&page) || page["pending"] == true;
        let failed = !pending && !page["error"].is_null();
        if self.panel.git
            && (self.panel.unassociated || (!pending && page["unassociated"] == true))
            && self.panel.cache.is_empty()
        {
            return wrap_right_click(
                div()
                    .p_3()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.text_secondary))
                    .child(self.tr(Key::NoRepository)),
                root,
                cx,
            )
            .into_any_element();
        }
        if self.panel.cache.is_empty() && (pending || failed) {
            let msg = if pending {
                self.tr(Key::Loading)
            } else if page["error"] == "timeout" {
                self.tr(Key::RequestTimedOut)
            } else {
                self.tr(Key::DirectoryOrRepositoryUnavailable)
            };
            return wrap_right_click(
                div()
                    .p_3()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(if failed {
                        theme.state_blocked
                    } else {
                        theme.text_secondary
                    }))
                    .child(msg),
                root,
                cx,
            )
            .into_any_element();
        }

        let pending_path = pending
            .then_some(self.panel.request_path.as_deref())
            .flatten();
        let rows = flatten_tree(&root, &self.panel.cache, &self.panel.expanded, pending_path);
        let has_children = rows.len() > 1;
        let show_empty_hint = !has_children && rows.first().is_some_and(|r| r.expanded);
        let empty_hint = show_empty_hint.then(|| {
            div()
                .px_3()
                .py_1p5()
                .text_size(px(TEXT_SM))
                .text_color(rgb(theme.text_secondary))
                .child(if self.panel.git {
                    self.tr(Key::NoChanges)
                } else {
                    self.tr(Key::EmptyFolder)
                })
        });
        let dir_err_bar = (!self.panel.dir_errors.is_empty()).then(|| {
            let (err_path, err_msg) = self.panel.dir_errors.iter().next().unwrap();
            let retry_path = err_path.clone();
            let name = err_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("dir")
                .to_owned();
            div()
                .flex_none()
                .w_full()
                .px_2p5()
                .py_1()
                .border_b_1()
                .border_color(glass.border_subtle(theme))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_size(px(TEXT_SM))
                .text_color(rgb(theme.state_error))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("{name}: {err_msg}")),
                )
                .child(
                    div()
                        .id("tree-dir-retry")
                        .flex_none()
                        .cursor_pointer()
                        .text_color(rgb(theme.accent_primary))
                        .child(self.tr(Key::Retry))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.panel.dir_errors.remove(&retry_path);
                            let busy = v.panel.request_path.is_some();
                            v.fetch_dir(retry_path.clone(), busy);
                            cx.notify();
                        })),
                )
        });
        let truncated_any = if self.panel.git {
            self.panel.truncated
        } else {
            !self.panel.dir_truncated.is_empty()
        };

        let row_h = (self.prefs.ui_font_size * 1.9).round().max(ROW_HEIGHT);
        let scroll_y = (-f32::from(self.panel.scroll.offset().y)).max(0.0);
        let (overflow_label, sticky) = sticky_ancestors(&rows, scroll_y, row_h, MAX_STICKY_DEPTH);

        let git_meta_bar = ((self.panel.git && (self.panel.branch.is_some() || truncated_any))
            || (!self.panel.git && truncated_any))
            .then(|| {
                div()
                    .flex_none()
                    .w_full()
                    .px_2p5()
                    .py_1()
                    .border_b_1()
                    .border_color(glass.border_subtle(theme))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(theme.text_secondary))
                    .when_some(
                        self.panel
                            .git
                            .then_some(self.panel.branch.clone())
                            .flatten(),
                        |d, br| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        Icon::new(IconName::GitBranch)
                                            .size(IconSize::Xs)
                                            .color(rgb(theme.text_secondary)),
                                    )
                                    .child(div().truncate().child(br)),
                            )
                        },
                    )
                    .when(truncated_any, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme.state_blocked))
                                .child(self.tr(Key::DirectoryTruncated)),
                        )
                    })
            });

        let sticky_bar = (!sticky.is_empty() || overflow_label.is_some()).then(|| {
            // Flat sticky bar: matches rail surface (no dark box) and clips top corners cleanly.
            let mut bar = div()
                .flex_none()
                .w_full()
                .px_1p5()
                .py_1()
                .rounded_t(px(11.))
                .border_b_1()
                .border_color(glass.border_subtle(theme))
                .flex()
                .flex_col();
            if let Some(prefix) = overflow_label {
                bar = bar.child(
                    div()
                        .h(px(20.))
                        .px_2()
                        .flex()
                        .items_center()
                        .truncate()
                        .text_size(px(TEXT_SM))
                        .text_color(rgb(theme.text_secondary))
                        .child(prefix),
                );
            }
            for (i, srow) in sticky.iter().enumerate() {
                bar = bar.child(self.tree_row_element(srow, true, i, cx));
            }
            bar
        });

        let mut list = div()
            .id("file-tree-scroll")
            .track_scroll(&self.panel.scroll)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .p_1p5()
            .flex()
            .flex_col();
        for (idx, row) in rows.iter().enumerate() {
            list = list.child(self.tree_row_element(row, false, idx, cx));
        }

        wrap_right_click(
            div()
                .children(git_meta_bar)
                .children(dir_err_bar)
                .children(sticky_bar)
                .child(list.children(empty_hint)),
            root,
            cx,
        )
        .into_any_element()
    }

    pub(crate) fn file_context_menu(
        &self,
        menu: FileMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let glass = self.glass();
        let abs = menu.path.display().to_string();
        let rel = menu.relative.clone();
        let target_dir = if menu.is_dir {
            menu.path.clone()
        } else {
            menu.path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| menu.path.clone())
        };
        let refresh_dir = self.panel.cwd.clone().unwrap_or_else(|| target_dir.clone());
        let vp = window.viewport_size();
        let max_h = (f32::from(vp.height) - 16.0).max(120.0);
        let (left_x, top_y) = clamp_popup_pos(
            menu.x,
            menu.y,
            210.,
            188.0_f32.min(max_h),
            f32::from(vp.width),
            f32::from(vp.height),
        );
        popover_surface(t, glass)
            .id("file-context-menu")
            .occlude()
            .absolute()
            .left(px(left_x))
            .top(px(top_y))
            .w(px(210.))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .p_1p5()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                menu_item(
                    "file-ctx-abs",
                    t,
                    glass,
                    IconName::Copy,
                    self.tr(Key::CopyAbsPath),
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    cx.write_to_clipboard(ClipboardItem::new_string(abs.clone()));
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "file-ctx-rel",
                    t,
                    glass,
                    IconName::FileText,
                    self.tr(Key::CopyRelPath),
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    cx.write_to_clipboard(ClipboardItem::new_string(rel.clone()));
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "file-ctx-open-term",
                    t,
                    glass,
                    IconName::Terminal,
                    self.tr(Key::OpenFolderInTerminal),
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    // Structured launch avoids injecting `cd "..."\r` into a busy shell/TUI.
                    let argv = v.resolve_shell_argv(None);
                    v.send.send(Command::Action(Action::New {
                        argv,
                        cwd: target_dir.clone(),
                        background: false,
                        expected_layout_rev: v.data.workspace.layout_rev,
                    }));
                    cx.notify();
                })),
            )
            .child(div().my_1().h(px(1.)).bg(glass.border_subtle(t)))
            .child(
                menu_item(
                    "file-ctx-refresh",
                    t,
                    glass,
                    IconName::RefreshCw,
                    self.tr(Key::Refresh),
                    None,
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.dismiss_popups();
                    v.panel.reset_for_refresh(&refresh_dir);
                    v.fetch_dir(refresh_dir.clone(), false);
                    cx.notify();
                })),
            )
            .child(
                menu_item(
                    "file-ctx-collapse",
                    t,
                    glass,
                    IconName::Minimize2,
                    self.tr(Key::CollapseAll),
                    None,
                    false,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.dismiss_popups();
                    let root = v.panel.display_root().cloned();
                    v.panel.expanded.clear();
                    if let Some(r) = root {
                        v.panel.expanded.insert(r);
                    }
                    cx.notify();
                })),
            )
            .with_animation(
                "file-ctx-enter",
                Animation::new(Duration::from_millis(POPOVER_MS)),
                move |d, prog| {
                    let s = spring_soft(prog);
                    d.opacity(prog.clamp(0.0, 1.0))
                        .top(px(top_y - 6. * (1. - s)))
                },
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod panel_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sync_detects_cwd_change_in_files_mode() {
        let mut p = Panel {
            target: Some("t1".into()),
            git: false,
            cwd: Some(PathBuf::from("C:/Personal folder/code/Loomterm")),
            ..Default::default()
        };
        assert!(!p.should_resync(
            &Some("t1".into()),
            &Some(PathBuf::from("C:/Personal folder/code/Loomterm"))
        ));
        assert!(p.should_resync(
            &Some("t1".into()),
            &Some(PathBuf::from("C:/Personal folder"))
        ));
        p.git = true;
        assert!(p.should_resync(
            &Some("t1".into()),
            &Some(PathBuf::from("C:/Personal folder"))
        ));
    }

    #[test]
    fn git_mode_uses_reported_repo_root_not_shell_cwd() {
        let repo_root = std::env::temp_dir().join("loomterm-panel-repo");
        let cwd = repo_root.join("crates").join("loom-ui");
        let mut p = Panel {
            target: Some("t1".into()),
            git: true,
            cwd: Some(cwd.clone()),
            ..Default::default()
        };
        let _ = p.query(cwd.clone());
        let page = json!({
            "generation": p.generation,
            "path": cwd.display().to_string(),
            "root": repo_root.display().to_string(),
            "branch": "main",
            "pending": false,
            "error": null,
            "truncated": false,
            "changes": [{"path": "README.md", "status": "M"}],
        });
        assert!(p.ingest(&page).is_none());
        assert_eq!(p.display_root(), Some(&repo_root));
        assert_eq!(p.branch.as_deref(), Some("main"));
        assert_eq!(p.cache[&repo_root][0].path, repo_root.join("README.md"));
    }

    #[test]
    fn concurrent_dir_expands_queue_without_dropping() {
        let root = PathBuf::from("C:/repo");
        let d1 = root.join("src");
        let d2 = root.join("docs");
        let mut p = Panel {
            cwd: Some(root.clone()),
            ..Default::default()
        };
        let _ = p.query(root.clone());
        p.enqueue_dir(d1.clone());
        p.enqueue_dir(d1.clone());
        p.enqueue_dir(d2.clone());
        assert_eq!(p.pending_queue.len(), 2);
        let page = json!({
            "generation": p.generation,
            "path": root.display().to_string(),
            "pending": false,
            "error": null,
            "entries": [],
        });
        let next = p.ingest(&page);
        assert!(matches!(next, Some(Action::FilesList { path, .. }) if path == d1));
        assert_eq!(p.pending_queue.len(), 1);
        assert_eq!(p.pending_queue[0], d2);
    }

    #[test]
    fn dir_error_advances_queue_and_refresh_keeps_inflight_dir() {
        let root = PathBuf::from("C:/repo");
        let a = root.join("a");
        let b = root.join("b");
        let mut p = Panel {
            cwd: Some(root.clone()),
            ..Default::default()
        };
        let _ = p.query(a.clone());
        p.enqueue_dir(b.clone());
        let timeout = json!({
            "generation": p.generation,
            "path": a.display().to_string(),
            "pending": false,
            "error": "timeout",
        });
        let next = p.ingest(&timeout);
        assert!(matches!(next, Some(Action::FilesList { path, .. }) if path == b));
        assert_eq!(p.dir_errors.get(&a).map(String::as_str), Some("timeout"));

        // Refresh while `a` is in-flight must still re-enqueue `a` alongside `b`.
        p.expanded.insert(root.clone());
        p.expanded.insert(a.clone());
        p.expanded.insert(b.clone());
        let _ = p.query(a.clone());
        p.reset_for_refresh(&root);
        assert!(p.request_path.is_none());
        assert!(p.pending_queue.contains(&a));
        assert!(p.pending_queue.contains(&b));
    }

    #[test]
    fn git_conflict_colors_take_precedence_over_add_and_delete() {
        let t = crate::ThemeTokens::dark();
        assert_eq!(git_status_color("AU", t), t.state_error);
        assert_eq!(git_status_color("UA", t), t.state_error);
        assert_eq!(git_status_color("AA", t), t.state_error);
        assert_eq!(git_status_color("DD", t), t.state_error);
        assert_eq!(git_status_color("UU", t), t.state_error);
        assert_eq!(git_status_color("??", t), t.state_done);
        assert_eq!(git_status_color("A", t), t.state_done);
        assert_eq!(git_status_color("M", t), t.state_blocked);
    }

    #[test]
    fn same_cwd_pane_switch_keeps_tree_without_resync() {
        let cwd = Some(PathBuf::from("C:/Personal folder/code/Loomterm"));
        let p = Panel {
            target: Some("t1".into()),
            git: false,
            cwd: cwd.clone(),
            ..Default::default()
        };
        assert!(!p.should_resync(&Some("t2".into()), &cwd));
        assert!(p.should_resync(&Some("t2".into()), &Some(PathBuf::from("C:/Other"))));
    }

    #[test]
    fn root_lru_cache_restores_snapshot_and_caps_at_eight() {
        let mut p = Panel::default();
        for i in 0..10 {
            let dir = PathBuf::from(format!("C:/dir_{i}"));
            p.cwd = Some(dir.clone());
            p.cache.clear();
            p.cache.insert(dir.clone(), Vec::new());
            p.expanded.clear();
            p.expanded.insert(dir);
            p.stash_current_root();
        }
        assert_eq!(p.root_lru.len(), MAX_ROOT_CACHE);
        // Oldest two (`dir_0`, `dir_1`) evicted; `dir_2` still present.
        assert!(!p.restore_cached_root(false, Path::new("C:/dir_0")));
        assert!(!p.restore_cached_root(false, Path::new("C:/dir_1")));
        assert!(p.restore_cached_root(false, Path::new("C:/dir_2")));
        assert!(p.cache.contains_key(Path::new("C:/dir_2")));
    }

    #[test]
    fn git_unassociated_sets_explicit_no_repo_state() {
        let cwd = PathBuf::from("C:/home/user");
        let mut p = Panel {
            target: Some("t1".into()),
            git: true,
            cwd: Some(cwd.clone()),
            ..Default::default()
        };
        let _ = p.query(cwd.clone());
        let page = json!({
            "generation": p.generation,
            "path": cwd.display().to_string(),
            "pending": false,
            "error": null,
            "unassociated": true,
        });
        assert!(p.ingest(&page).is_none());
        assert!(p.unassociated);
        assert!(p.cache.is_empty());
        assert!(p.request_path.is_none());
    }
}
