//! Import the GUI's sessions.json as inactive Daemon workspace layout.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::Deserialize;

use super::{
    Group, GroupId, Launch, LayoutState, MAX_GROUPS, MAX_PANES, MAX_TABS, PaneId, Tab, TabId,
};
use crate::layout::{Axis, Layout};

const MAX_FILE: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    sessions: Vec<SavedSession>,
    groups: Vec<SavedGroup>,
    shown: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSession {
    name: String,
    group: Option<u64>,
    focused: usize,
    layout: SavedLayout,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedGroup {
    id: u64,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SavedLayout {
    Pane {
        shell: String,
        args: Vec<String>,
        #[serde(with = "folder")]
        folder: PathBuf,
    },
    Split {
        down: bool,
        share: f32,
        first: Box<SavedLayout>,
        second: Box<SavedLayout>,
    },
}

pub(super) fn load(path: &Path) -> anyhow::Result<Option<LayoutState>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("Open {}", path.display())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("Read {}", path.display()))?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "Legacy sessions file {} exceeds its size limit",
        path.display()
    );
    let saved: Saved =
        serde_json::from_slice(&bytes).with_context(|| format!("Decode {}", path.display()))?;
    saved
        .import()
        .with_context(|| format!("Import {}", path.display()))
        .map(Some)
}

impl Saved {
    fn import(self) -> anyhow::Result<LayoutState> {
        ensure!(
            self.sessions.len() <= MAX_TABS && self.groups.len() <= MAX_GROUPS,
            "Legacy sessions exceed workspace layout limits"
        );
        let mut state = LayoutState::default();
        let used_groups: BTreeSet<_> = self.sessions.iter().filter_map(|tab| tab.group).collect();
        let mut group_ids = BTreeMap::new();
        let mut seen_groups = BTreeSet::new();
        for group in self.groups {
            ensure!(
                seen_groups.insert(group.id),
                "Duplicate legacy Group ID {}",
                group.id
            );
            if used_groups.contains(&group.id) {
                let id = GroupId(state.id()?);
                state.groups.push(Group {
                    id,
                    name: group.name,
                });
                group_ids.insert(group.id, id);
            }
        }
        for (index, session) in self.sessions.into_iter().enumerate() {
            let id = TabId(state.id()?);
            let mut pane_count = 0;
            let layout = session
                .layout
                .import(&mut state, &mut pane_count)
                .with_context(|| format!("Legacy Tab {}", index + 1))?;
            let focused = layout
                .order()
                .get(session.focused)
                .copied()
                .unwrap_or_else(|| layout.first());
            state.tabs.push(Tab {
                id,
                name: session.name,
                group: session.group.and_then(|old| group_ids.get(&old).copied()),
                layout,
                focused,
            });
        }
        state.selected = state
            .tabs
            .get(self.shown)
            .or_else(|| state.tabs.first())
            .map(|tab| tab.id);
        state.validate()?;
        Ok(state)
    }
}

impl SavedLayout {
    fn import(
        self,
        state: &mut LayoutState,
        pane_count: &mut usize,
    ) -> anyhow::Result<Layout<PaneId>> {
        match self {
            Self::Pane {
                shell,
                mut args,
                folder,
            } => {
                ensure!(*pane_count < MAX_PANES, "Legacy Tab has too many Panes");
                ensure!(
                    !shell.is_empty() || args.is_empty(),
                    "Legacy Pane has arguments without a program"
                );
                if !shell.is_empty() {
                    args.insert(0, shell);
                }
                let id = PaneId(state.id()?);
                state.launches.insert(
                    id,
                    Launch {
                        cwd: folder,
                        program: args,
                        shell_integration: Some(true),
                    },
                );
                *pane_count += 1;
                Ok(Layout::Pane(id))
            }
            Self::Split {
                down,
                share,
                first,
                second,
            } => {
                ensure!(0.0 < share && share < 1.0, "Invalid legacy Split ratio");
                let axis = if down {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                };
                Ok(Layout::Split(
                    axis,
                    share,
                    Box::new(first.import(state, pane_count)?),
                    Box::new(second.import(state, pane_count)?),
                ))
            }
        }
    }
}

pub(super) mod folder {
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Folder {
        Text(String),
        #[cfg(unix)]
        Bytes(Vec<u8>),
    }

    pub(in super::super) fn serialize<S: Serializer>(
        path: &Path,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        if let Some(text) = path.to_str() {
            return text.serialize(to);
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            path.as_os_str().as_bytes().serialize(to)
        }
        #[cfg(not(unix))]
        Err(serde::ser::Error::custom(
            "Workspace path is not valid Unicode",
        ))
    }

    pub(in super::super) fn deserialize<'de, D: Deserializer<'de>>(
        from: D,
    ) -> Result<PathBuf, D::Error> {
        match Folder::deserialize(from)? {
            Folder::Text(text) => Ok(text.into()),
            #[cfg(unix)]
            Folder::Bytes(bytes) => {
                use std::os::unix::ffi::OsStringExt;
                Ok(std::ffi::OsString::from_vec(bytes).into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn pane(folder: impl serde::Serialize, shell: &str, args: &[&str]) -> Value {
        json!({"pane": {"folder": folder, "shell": shell, "args": args}})
    }

    fn sample(folder: &Path) -> Value {
        let default = pane(folder, "", &[]);
        let shell = pane(folder, "custom-shell", &["argument with spaces", ""]);
        json!({
            "sessions": [
                {"name": "Solo", "group": 999, "focused": 100, "layout": default},
                {"name": "Grouped", "group": 100, "focused": 1, "layout": {"split": {
                    "down": true, "share": 0.25, "first": default, "second": shell
                }}}
            ],
            "groups": [{"id": 100, "name": "Work"}, {"id": 42, "name": "Empty"}],
            "shown": 1
        })
    }

    fn import(value: Value) -> anyhow::Result<LayoutState> {
        serde_json::from_value::<Saved>(value)?.import()
    }

    #[test]
    fn preserves_tab_order_split_focus_and_structured_launch() {
        let cwd = std::env::temp_dir().join("loomterm-legacy-missing-folder");
        let state = import(sample(&cwd)).unwrap();
        assert_eq!(state.tabs[0].name, "Solo");
        assert_eq!(state.tabs[0].group, None);
        assert_eq!(state.tabs[0].focused, state.tabs[0].layout.first());
        assert_eq!(state.groups.len(), 1);
        assert_eq!(state.groups[0].name, "Work");
        let tab = &state.tabs[1];
        assert_eq!(state.selected, Some(tab.id));
        assert_eq!(tab.group, Some(state.groups[0].id));
        let panes = tab.layout.order();
        assert_eq!(tab.focused, panes[1]);
        assert!(
            matches!(&tab.layout, Layout::Split(Axis::Vertical, share, _, _) if *share == 0.25)
        );
        assert!(state.launches[&panes[0]].program.is_empty());
        let launch = &state.launches[&panes[1]];
        assert_eq!(launch.cwd, cwd);
        assert_eq!(launch.program, ["custom-shell", "argument with spaces", ""]);
        assert_eq!(launch.shell_integration, Some(true));
    }

    #[test]
    fn imports_long_tab_and_group_names_without_modifying_them() {
        let cwd = std::env::temp_dir();
        let ascii = "a".repeat(129);
        let unicode = "界".repeat(43);
        let group = "Mixed 组🙂".repeat(19);
        let mut document = sample(&cwd);
        document["sessions"][0]["name"] = json!(ascii);
        document["sessions"][1]["name"] = json!(unicode);
        document["groups"][0]["name"] = json!(group);
        let state = import(document).unwrap();
        assert_eq!(state.tabs[0].name, ascii);
        assert_eq!(state.tabs[1].name, unicode);
        assert_eq!(state.groups[0].name, group);

        let reopened: LayoutState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap())
            .expect("persisted layout decodes");
        reopened.validate().expect("imported layout reopens");
        assert_eq!(reopened.tabs[0].name, ascii);
        assert_eq!(reopened.tabs[1].name, unicode);
        assert_eq!(reopened.groups[0].name, group);
    }

    #[test]
    fn malformed_layout_is_rejected() {
        let mut document = sample(&std::env::temp_dir());
        document["groups"][1]["id"] = json!(100);
        assert!(import(document.clone()).is_err());
        document["groups"][1]["id"] = json!(42);
        document["sessions"][1]["layout"]["split"]["share"] = json!(1.0);
        assert!(import(document.clone()).is_err());
        document["sessions"][1]["layout"]["split"]["share"] = json!(0.25);
        document["sessions"][1]["layout"]["split"]["first"]["pane"]["args"] = json!(["orphan"]);
        assert!(import(document).is_err());
    }

    #[test]
    fn older_selection_falls_back_to_first_tab_and_empty_layout_stays_empty() {
        let mut document = sample(&std::env::temp_dir());
        document["shown"] = json!(10);
        let state = import(document).unwrap();
        assert_eq!(state.selected, Some(state.tabs[0].id));
        let empty = import(json!({"sessions": [], "groups": [], "shown": 0})).unwrap();
        assert!(empty.tabs.is_empty());
        assert!(empty.selected.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn reads_legacy_folder_bytes_and_encodes_them_without_loss() {
        use std::os::unix::ffi::OsStrExt;

        #[derive(Deserialize, serde::Serialize)]
        struct LaunchFolder(#[serde(with = "folder")] PathBuf);

        let raw = b"/tmp/loomterm-\xff";
        let path: LaunchFolder = serde_json::from_value(json!(raw)).unwrap();
        assert_eq!(path.0.as_os_str().as_bytes(), raw);
        assert_eq!(serde_json::to_value(path).unwrap(), json!(raw));
    }
}
