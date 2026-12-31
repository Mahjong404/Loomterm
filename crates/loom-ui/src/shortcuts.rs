//! Window-level keyboard shortcuts with safe modal gating and smart Ctrl+C.
use crate::{Command, WorkspaceView, theme::CursorKind};
use gpui::{Context, KeyDownEvent, Window};
use loom_core::Axis;
use loom_protocol::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutCommand {
    NewTab,
    ClosePane,
    NextTab,
    PrevTab,
    SelectTab(usize),
    LastTab,
    SplitRight,
    SplitDown,
    NextPane,
    PrevPane,
    ZoomPane,
    ToggleSidebar,
    ToggleFiles,
    OpenSettings,
    Find,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ClearScreen,
    CopySelection,
    SelectAll,
    Paste,
}

pub fn match_shortcut(
    event: &KeyDownEvent,
    has_selection: bool,
    smart_ctrl_c: bool,
) -> Option<ShortcutCommand> {
    let k = &event.keystroke;
    let m = k.modifiers;
    let key = k.key.to_ascii_lowercase();
    let mac = cfg!(target_os = "macos");
    let primary = if mac { m.platform } else { m.control };

    if mac {
        if m.platform && !m.control && !m.alt {
            return match key.as_str() {
                "t" if !m.shift => Some(ShortcutCommand::NewTab),
                "w" if !m.shift => Some(ShortcutCommand::ClosePane),
                "d" if !m.shift => Some(ShortcutCommand::SplitRight),
                "d" if m.shift => Some(ShortcutCommand::SplitDown),
                "]" if !m.shift => Some(ShortcutCommand::NextPane),
                "[" if !m.shift => Some(ShortcutCommand::PrevPane),
                "z" if m.shift => Some(ShortcutCommand::ZoomPane),
                "b" if !m.shift => Some(ShortcutCommand::ToggleSidebar),
                "," if !m.shift => Some(ShortcutCommand::OpenSettings),
                "f" if !m.shift => Some(ShortcutCommand::Find),
                "=" | "+" => Some(ShortcutCommand::ZoomIn),
                "-" if !m.shift => Some(ShortcutCommand::ZoomOut),
                "0" if !m.shift => Some(ShortcutCommand::ZoomReset),
                "k" if !m.shift => Some(ShortcutCommand::ClearScreen),
                "c" if !m.shift => Some(ShortcutCommand::CopySelection),
                "a" if !m.shift => Some(ShortcutCommand::SelectAll),
                "v" if !m.shift => Some(ShortcutCommand::Paste),
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" if !m.shift => {
                    let idx = key.as_bytes()[0] - b'1';
                    Some(ShortcutCommand::SelectTab(idx as usize))
                }
                "9" if !m.shift => Some(ShortcutCommand::LastTab),
                _ => None,
            };
        }
        if m.platform && m.alt && !m.control && key == "b" {
            return Some(ShortcutCommand::ToggleFiles);
        }
    } else {
        if m.control && m.shift && !m.alt && !m.platform {
            return match key.as_str() {
                "t" => Some(ShortcutCommand::NewTab),
                "w" => Some(ShortcutCommand::ClosePane),
                "e" => Some(ShortcutCommand::SplitRight),
                "o" => Some(ShortcutCommand::SplitDown),
                "n" => Some(ShortcutCommand::NextPane),
                "p" => Some(ShortcutCommand::PrevPane),
                "z" => Some(ShortcutCommand::ZoomPane),
                "b" => Some(ShortcutCommand::ToggleSidebar),
                "f" => Some(ShortcutCommand::Find),
                "c" => Some(ShortcutCommand::CopySelection),
                "v" => Some(ShortcutCommand::Paste),
                "a" => Some(ShortcutCommand::SelectAll),
                "k" => Some(ShortcutCommand::ClearScreen),
                "tab" => Some(ShortcutCommand::PrevTab),
                _ => None,
            };
        }
        if m.control && m.shift && m.alt && !m.platform && key == "b" {
            return Some(ShortcutCommand::ToggleFiles);
        }
        if m.alt && !m.control && !m.shift && !m.platform {
            return match key.as_str() {
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" => {
                    let idx = key.as_bytes()[0] - b'1';
                    Some(ShortcutCommand::SelectTab(idx as usize))
                }
                "9" => Some(ShortcutCommand::LastTab),
                _ => None,
            };
        }
        if m.control && !m.alt && !m.platform {
            match key.as_str() {
                "insert" if !m.shift => return Some(ShortcutCommand::CopySelection),
                "c" if !m.shift && smart_ctrl_c && has_selection => {
                    return Some(ShortcutCommand::CopySelection);
                }
                "v" if !m.shift => return Some(ShortcutCommand::Paste),
                "," if !m.shift => return Some(ShortcutCommand::OpenSettings),
                "=" | "+" => return Some(ShortcutCommand::ZoomIn),
                "-" if !m.shift => return Some(ShortcutCommand::ZoomOut),
                "0" if !m.shift => return Some(ShortcutCommand::ZoomReset),
                _ => {}
            }
        }
        if m.shift && !m.control && !m.alt && !m.platform && key == "insert" {
            return Some(ShortcutCommand::Paste);
        }
    }

    if m.control && !m.alt && !m.platform && key == "tab" {
        return Some(if m.shift {
            ShortcutCommand::PrevTab
        } else {
            ShortcutCommand::NextTab
        });
    }
    let _ = primary;
    None
}

impl WorkspaceView {
    pub(crate) fn run_shortcut(
        &mut self,
        cmd: ShortcutCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            ShortcutCommand::NewTab => self.launch_here(None, None),
            ShortcutCommand::ClosePane => self.close_active_pane(cx),
            ShortcutCommand::NextTab => self.step_tab(true, cx),
            ShortcutCommand::PrevTab => self.step_tab(false, cx),
            ShortcutCommand::SelectTab(idx) => {
                if let Some(tab) = self.data.workspace.tabs.get(idx) {
                    let tab_id = tab.id.clone();
                    if let Some(first) = crate::workspace::panes(tab).first() {
                        let pane_id = first.id.clone();
                        self.select(tab_id, pane_id, cx);
                    }
                }
            }
            ShortcutCommand::LastTab => {
                if let Some(tab) = self.data.workspace.tabs.last() {
                    let tab_id = tab.id.clone();
                    if let Some(first) = crate::workspace::panes(tab).first() {
                        let pane_id = first.id.clone();
                        self.select(tab_id, pane_id, cx);
                    }
                }
            }
            ShortcutCommand::SplitRight => {
                if !self.pane.is_empty() {
                    self.launch_here(Some((self.pane.clone(), Axis::Horizontal)), None);
                }
            }
            ShortcutCommand::SplitDown => {
                if !self.pane.is_empty() {
                    self.launch_here(Some((self.pane.clone(), Axis::Vertical)), None);
                }
            }
            ShortcutCommand::NextPane => self.step_pane(true, cx),
            ShortcutCommand::PrevPane => self.step_pane(false, cx),
            ShortcutCommand::ZoomPane => {
                if !self.pane.is_empty() {
                    let animated = !self.prefs.reduced_motion
                        && !cx.reduce_motion()
                        && window.is_window_active();
                    if self.shell.zoom.as_ref() == Some(&self.pane) {
                        self.shell.start_zoom(None, animated);
                    } else {
                        self.shell.start_zoom(Some(self.pane.clone()), animated);
                    }
                    cx.notify();
                }
            }
            ShortcutCommand::ToggleSidebar => {
                self.show_sidebar = !self.show_sidebar;
                if self.show_sidebar && self.shell.narrow() {
                    self.close_panel();
                }
                cx.notify();
            }
            ShortcutCommand::ToggleFiles => {
                if self.show_right && !self.panel.git {
                    self.close_panel();
                } else {
                    self.open_panel(false);
                }
                cx.notify();
            }
            ShortcutCommand::OpenSettings => self.open_settings_window(cx),
            ShortcutCommand::Find => self.open_find_bar(window, cx),
            ShortcutCommand::ZoomIn => {
                self.prefs.font_size = (self.prefs.font_size + 1.0).min(22.0);
                cx.notify();
            }
            ShortcutCommand::ZoomOut => {
                self.prefs.font_size = (self.prefs.font_size - 1.0).max(10.0);
                cx.notify();
            }
            ShortcutCommand::ZoomReset => {
                self.prefs.font_size = 13.5;
                cx.notify();
            }
            ShortcutCommand::ClearScreen => {
                if let Some(frame) = self.active_frame().filter(|f| f.control) {
                    self.send.send(Command::Input(
                        frame.target.clone(),
                        crate::TerminalInput::Key {
                            key: "l".into(),
                            modifiers: 1 << 2,
                        },
                    ));
                }
            }
            ShortcutCommand::CopySelection => {
                self.copy_active_selection(cx);
            }
            ShortcutCommand::SelectAll => {
                self.select_all_visible(cx);
            }
            ShortcutCommand::Paste => {
                if let Some(item) = cx.read_from_clipboard() {
                    gpui::EntityInputHandler::paste(self, item, window, cx);
                }
            }
        }
    }

    pub(crate) fn close_active_pane(&mut self, cx: &mut Context<Self>) {
        if self.pane.is_empty() {
            return;
        }
        let target = self.pane.clone();
        let revision = self.data.workspace.layout_rev;
        let running = self
            .active_target()
            .is_some_and(|t| self.data.metadata[t]["running"] == true);
        if running {
            let (title, cwd) = self
                .active_target()
                .map(|tid| {
                    let meta = &self.data.metadata[tid.as_str()];
                    let title = meta["title"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(tid.as_str())
                        .to_owned();
                    let cwd = meta["cwd"].as_str().unwrap_or("").to_owned();
                    (title, cwd)
                })
                .unwrap_or_default();
            self.shell.confirm_pane_named(target, revision, title, cwd);
            cx.notify();
        } else {
            self.send.send(Command::Action(Action::PaneClose {
                target,
                terminate: false,
                expected_layout_rev: revision,
            }));
        }
    }

    pub(crate) fn step_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let tabs = &self.data.workspace.tabs;
        if tabs.len() < 2 {
            return;
        }
        let cur = tabs.iter().position(|t| t.id == self.tab).unwrap_or(0);
        let next = if forward {
            (cur + 1) % tabs.len()
        } else {
            (cur + tabs.len() - 1) % tabs.len()
        };
        let tab = &tabs[next];
        if let Some(pane) = crate::workspace::panes(tab).first() {
            self.select(tab.id.clone(), pane.id.clone(), cx);
        }
    }

    pub(crate) fn step_pane(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.data.workspace.tabs.iter().find(|t| t.id == self.tab) else {
            return;
        };
        let list = crate::workspace::panes(tab);
        if list.len() < 2 {
            return;
        }
        let cur = list.iter().position(|p| p.id == self.pane).unwrap_or(0);
        let next = if forward {
            (cur + 1) % list.len()
        } else {
            (cur + list.len() - 1) % list.len()
        };
        self.select(self.tab.clone(), list[next].id.clone(), cx);
    }

    pub(crate) fn effective_cursor_kind(&self) -> CursorKind {
        self.prefs.cursor_kind
    }
}

/// Formats a compact shortcut hint for the read-only cheatsheet.
pub(crate) fn cheatsheet(chinese: bool) -> Vec<(&'static str, &'static str)> {
    let mac = cfg!(target_os = "macos");
    if chinese {
        vec![
            ("新建标签页", if mac { "Cmd+T" } else { "Ctrl+Shift+T" }),
            ("关闭当前窗格", if mac { "Cmd+W" } else { "Ctrl+Shift+W" }),
            (
                "向右 / 向下分屏",
                if mac {
                    "Cmd+D / Cmd+Shift+D"
                } else {
                    "Ctrl+Shift+E / Ctrl+Shift+O"
                },
            ),
            ("切换标签页", "Ctrl+Tab / Ctrl+Shift+Tab"),
            (
                "按序号切标签 (1–9)",
                if mac { "Cmd+1..9" } else { "Alt+1..9" },
            ),
            (
                "切换 / 放大窗格",
                if mac {
                    "Cmd+]·[ / Cmd+Shift+Z"
                } else {
                    "Ctrl+Shift+N·P / Ctrl+Shift+Z"
                },
            ),
            ("终端内搜索", if mac { "Cmd+F" } else { "Ctrl+Shift+F" }),
            (
                "复制 / 粘贴",
                if mac {
                    "Cmd+C / Cmd+V"
                } else {
                    "智能 Ctrl+C · Ctrl+Shift+C / Ctrl+V"
                },
            ),
            (
                "全选 / 清屏",
                if mac {
                    "Cmd+A / Cmd+K"
                } else {
                    "Ctrl+Shift+A / Ctrl+Shift+K"
                },
            ),
            (
                "放大 / 缩小 / 重置字号",
                if mac {
                    "Cmd+= / Cmd+- / Cmd+0"
                } else {
                    "Ctrl+= / Ctrl+- / Ctrl+0"
                },
            ),
            ("显示/隐藏侧栏", if mac { "Cmd+B" } else { "Ctrl+Shift+B" }),
            (
                "显示/隐藏文件面板",
                if mac { "Cmd+Alt+B" } else { "Ctrl+Shift+Alt+B" },
            ),
            ("打开独立设置窗口", if mac { "Cmd+," } else { "Ctrl+," }),
        ]
    } else {
        vec![
            ("New tab", if mac { "Cmd+T" } else { "Ctrl+Shift+T" }),
            ("Close pane", if mac { "Cmd+W" } else { "Ctrl+Shift+W" }),
            (
                "Split right / down",
                if mac {
                    "Cmd+D / Cmd+Shift+D"
                } else {
                    "Ctrl+Shift+E / Ctrl+Shift+O"
                },
            ),
            ("Next / previous tab", "Ctrl+Tab / Ctrl+Shift+Tab"),
            ("Tab 1–9", if mac { "Cmd+1..9" } else { "Alt+1..9" }),
            (
                "Cycle / zoom pane",
                if mac {
                    "Cmd+]·[ / Cmd+Shift+Z"
                } else {
                    "Ctrl+Shift+N·P / Ctrl+Shift+Z"
                },
            ),
            (
                "Find in terminal",
                if mac { "Cmd+F" } else { "Ctrl+Shift+F" },
            ),
            (
                "Copy / paste",
                if mac {
                    "Cmd+C / Cmd+V"
                } else {
                    "Smart Ctrl+C · Ctrl+Shift+C / Ctrl+V"
                },
            ),
            (
                "Select all / clear",
                if mac {
                    "Cmd+A / Cmd+K"
                } else {
                    "Ctrl+Shift+A / Ctrl+Shift+K"
                },
            ),
            (
                "Zoom in / out / reset",
                if mac {
                    "Cmd+= / Cmd+- / Cmd+0"
                } else {
                    "Ctrl+= / Ctrl+- / Ctrl+0"
                },
            ),
            ("Toggle sidebar", if mac { "Cmd+B" } else { "Ctrl+Shift+B" }),
            (
                "Toggle files panel",
                if mac { "Cmd+Alt+B" } else { "Ctrl+Shift+Alt+B" },
            ),
            ("Open Settings window", if mac { "Cmd+," } else { "Ctrl+," }),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn ev(key: &str, modifiers: Modifiers) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.into(),
                key_char: None,
            },
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[test]
    fn smart_ctrl_c_only_copies_when_selection_exists() {
        if cfg!(target_os = "macos") {
            return;
        }
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(
            match_shortcut(&ev("c", ctrl), true, true),
            Some(ShortcutCommand::CopySelection)
        );
        assert_eq!(match_shortcut(&ev("c", ctrl), false, true), None);
        assert_eq!(match_shortcut(&ev("c", ctrl), true, false), None);
        assert_eq!(
            match_shortcut(&ev(",", ctrl), false, true),
            Some(ShortcutCommand::OpenSettings)
        );
    }
}
