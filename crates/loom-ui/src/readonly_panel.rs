//! The panel navigates on the Provider. Rendering a row performs no I/O.
use crate::{Command, WorkspaceView};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, rgb,
};
use loom_protocol::Action;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Panel {
    target: Option<String>,
    pub(crate) git: bool,
    root: Option<PathBuf>,
    path: Option<PathBuf>,
    generation: u64,
    previous: Option<Value>,
}

impl Panel {
    fn matches(&self, page: &Value) -> bool {
        page["generation"].as_u64() == Some(self.generation)
            && self
                .path
                .as_deref()
                .is_some_and(|path| page["path"].as_str().is_some_and(|s| Path::new(s) == path))
    }

    fn query(&mut self, path: PathBuf) -> Option<Action> {
        let root = self.root.as_ref()?;
        if !path.starts_with(root) {
            return None;
        }
        if self.path.as_ref() != Some(&path) {
            self.previous = None;
        }
        self.path = Some(path.clone());
        self.generation = self.generation.checked_add(1)?;
        let generation = self.generation;
        Some(if self.git {
            Action::GitStatus { path, generation }
        } else {
            Action::FilesList {
                path,
                root: root.clone(),
                generation,
            }
        })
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
        if self.panel.path.is_some() {
            self.send.send(Command::Action(Action::PanelCancel {
                generation: self.panel.generation,
            }));
        }
        self.panel = Panel {
            generation: self.panel.generation,
            ..Default::default()
        };
    }

    fn navigate(&mut self, path: PathBuf) {
        if let Some(query) = self.panel.query(path) {
            self.send.send(Command::Action(query))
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
        // A Shell cd may change the Git context. Files retains an independently
        // navigated location until the target changes or Files is reopened.
        if self.panel.target != target
            || self.panel.git && self.panel.root != cwd
            || self.panel.root.is_none() && cwd.is_some()
        {
            let git = self.panel.git;
            self.close_panel();
            self.show_right = true;
            self.panel.target = target;
            self.panel.git = git;
            self.panel.root = cwd.clone();
            if let Some(path) = cwd {
                self.navigate(path)
            }
        }
    }

    fn panel_path(
        &self,
        index: usize,
        path: &Path,
        label: String,
        folder: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let target = path.to_path_buf();
        let open = path.to_path_buf();
        let color = self.theme.accent_selected;
        let row = div().flex().items_center().gap_1().w_full().py_1().child(
            div()
                .id(("open-entry", index))
                .min_w_0()
                .flex_1()
                .truncate()
                .cursor_pointer()
                .hover(move |d| d.bg(rgb(color)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if folder {
                        this.navigate(open.clone());
                        cx.notify();
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(open.display().to_string()))
                    }
                })),
        );
        row.child(
            div()
                .id(("copy-path", index))
                .cursor_pointer()
                .px_1()
                .text_color(rgb(self.theme.accent_primary))
                .hover(move |e| e.bg(rgb(color)))
                .child(self.tr(crate::i18n::Key::Copy))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(target.display().to_string()))
                }),
        )
    }

    pub(crate) fn readonly_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(if self.panel.git {
                        "Git"
                    } else {
                        self.tr(crate::i18n::Key::Files)
                    })
                    .child(self.sheet_button(
                        "panel-close",
                        self.tr(crate::i18n::Key::Close),
                        cx,
                        |this, _| this.close_panel(),
                    )),
            );
        let Some(path) = self.panel.path.as_ref() else {
            return body
                .child(self.tr(crate::i18n::Key::NoLocalDirectoryAvailable))
                .into_any_element();
        };
        let mut controls = div().flex().gap_1().flex_wrap();
        if !self.panel.git
            && self.panel.root.as_ref() != Some(path)
            && let Some(parent) = path.parent()
        {
            let up = parent.to_owned();
            controls = controls.child(self.sheet_button(
                "up",
                self.tr(crate::i18n::Key::Up),
                cx,
                move |this, _| this.navigate(up.clone()),
            ));
        }
        let refresh = path.clone();
        controls = controls.child(self.sheet_button(
            "panel-refresh",
            self.tr(crate::i18n::Key::Refresh),
            cx,
            move |this, _| {
                let page = &this.data.panel;
                if this.panel.matches(page) && page["pending"] == false && page["error"].is_null() {
                    this.panel.previous = Some(page.clone());
                }
                this.navigate(refresh.clone());
            },
        ));
        body = body
            .child(self.panel_path(usize::MAX, path, path.display().to_string(), false, cx))
            .child(controls);
        let page = &self.data.panel;
        let pending = !self.panel.matches(page) || page["pending"] == true;
        let failed = !pending && !page["error"].is_null();
        if pending || failed {
            let message = if pending {
                self.tr(crate::i18n::Key::Loading)
            } else if page["error"] == "timeout" {
                self.tr(crate::i18n::Key::RequestTimedOut)
            } else {
                self.tr(crate::i18n::Key::DirectoryOrRepositoryUnavailable)
            };
            body = body.child(
                div()
                    .text_color(rgb(self.theme.state_blocked))
                    .child(message),
            );
            if pending {
                body = body.child(self.sheet_button(
                    "cancel",
                    self.tr(crate::i18n::Key::Cancel),
                    cx,
                    |this, _| this.close_panel(),
                ));
            }
        }
        let page = if pending || failed {
            let Some(old) = &self.panel.previous else {
                return body.into_any_element();
            };
            body = body.child(self.tr(crate::i18n::Key::ShowingStaleResults));
            old
        } else {
            page
        };
        if page["unassociated"] == true {
            return body
                .child(self.tr(crate::i18n::Key::NoRepository))
                .into_any_element();
        }
        if let Some(branch) = page["branch"].as_str() {
            body = body.child(
                div()
                    .truncate()
                    .child(format!("{} · {branch}", self.tr(crate::i18n::Key::Branch))),
            );
        }
        let mut rows = div()
            .id(("panel-rows", self.panel.generation as usize))
            .min_h_0()
            .flex_1()
            .overflow_y_scroll();
        let items = if self.panel.git {
            &page["changes"]
        } else {
            &page["entries"]
        };
        let root = page["root"].as_str().map(Path::new).unwrap_or(path);
        if items.as_array().is_some_and(Vec::is_empty) {
            rows = rows.child(if self.panel.git {
                self.tr(crate::i18n::Key::NoChanges)
            } else {
                self.tr(crate::i18n::Key::EmptyFolder)
            });
        }
        for (index, item) in items.as_array().into_iter().flatten().enumerate() {
            let Some(name) = item[if self.panel.git { "path" } else { "name" }].as_str() else {
                continue;
            };
            let folder = item["directory"] == true;
            let label = if folder {
                format!("▸ {name}")
            } else if let Some(status) = item["status"].as_str() {
                format!("{status}  {name}")
            } else {
                name.to_owned()
            };
            rows = rows.child(self.panel_path(index, &root.join(name), label, folder, cx));
        }
        if page["truncated"] == true {
            rows = rows.child(self.tr(crate::i18n::Key::ResultsTruncated))
        }
        body.child(rows).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn navigation_and_refresh_discard_out_of_order_results() {
        let mut panel = Panel {
            root: Some("repo".into()),
            ..Default::default()
        };
        let page = json!({"generation":1,"path":"repo"});
        assert!(panel.query("repo".into()).is_some());
        assert!(panel.matches(&page));
        assert!(panel.query("repo".into()).is_some());
        assert!(!panel.matches(&page));
        assert!(panel.query("elsewhere".into()).is_none());
        assert!(panel.query(Path::new("repo").join("src")).is_some());
        assert!(!panel.matches(&json!({"generation":3,"path":"repo"})));
    }
}
