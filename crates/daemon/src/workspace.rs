use std::{collections::BTreeMap, path::PathBuf};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    layout::{Axis, Layout},
    protocol::LaunchSpec,
};

pub(crate) const MAX_PANES: usize = 16;
const MAX_TABS: usize = 64;
const MAX_GROUPS: usize = 32;
const MAX_NAME_BYTES: usize = 128;
// Page zero includes up to 32 Groups and one Tab in a 64 KiB IPC frame.
const MAX_SAVED_NAME_JSON_BYTES: usize = 1024;
const MAX_LAUNCH_BYTES: usize = 4096;

macro_rules! id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);
    };
}

id!(PaneId);
id!(TabId);
id!(GroupId);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    #[serde(with = "legacy::folder")]
    pub cwd: PathBuf,
    pub program: Vec<String>,
    pub shell_integration: Option<bool>,
}

impl Launch {
    pub(crate) fn from_spec(spec: &LaunchSpec) -> Self {
        Self {
            cwd: spec.cwd.clone(),
            program: spec.program.clone(),
            shell_integration: spec.shell_integration,
        }
    }

    pub(crate) fn spec(self) -> LaunchSpec {
        LaunchSpec {
            cwd: self.cwd,
            program: self.program,
            shell_integration: self.shell_integration,
            env: Vec::new(),
            size: Default::default(),
            config: None,
            palette: None,
        }
    }

    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.cwd.is_absolute() && !self.cwd.as_os_str().as_encoded_bytes().contains(&0),
            "Invalid workspace working directory"
        );
        ensure!(
            !self.program.first().is_some_and(String::is_empty)
                && self.program.iter().all(|part| !part.contains('\0')),
            "Invalid workspace program or arguments"
        );
        ensure!(
            serde_json::to_vec(self)?.len() <= MAX_LAUNCH_BYTES,
            "Workspace launch data exceeds {MAX_LAUNCH_BYTES} bytes"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub id: TabId,
    pub name: String,
    pub group: Option<GroupId>,
    pub layout: Layout<PaneId>,
    pub focused: PaneId,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PaneState {
    pub id: PaneId,
    pub terminal: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkspacePage {
    pub revision: u64,
    pub count: usize,
    pub selected: Option<TabId>,
    pub groups: Vec<Group>,
    pub tab: Option<Tab>,
    pub panes: Vec<PaneState>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    NewTab {
        name: String,
        launch: Launch,
    },
    Split {
        tab: TabId,
        pane: PaneId,
        axis: Axis,
        launch: Launch,
    },
    Duplicate {
        tab: TabId,
        pane: PaneId,
        axis: Axis,
    },
    DuplicateTab {
        tab: TabId,
    },
    Open {
        pane: PaneId,
    },
    ClosePane {
        pane: PaneId,
    },
    CloseTab {
        tab: TabId,
    },
    Select {
        tab: TabId,
        pane: PaneId,
    },
    RenameTab {
        tab: TabId,
        name: String,
    },
    MoveTab {
        tab: TabId,
        index: usize,
    },
    NewGroup {
        name: String,
        tab: Option<TabId>,
    },
    RenameGroup {
        group: GroupId,
        name: String,
    },
    DeleteGroup {
        group: GroupId,
    },
    GroupTab {
        tab: TabId,
        group: Option<GroupId>,
    },
    Resize {
        tab: TabId,
        first: PaneId,
        second: PaneId,
        ratio: f32,
    },
    Swap {
        tab: TabId,
        first: PaneId,
        second: PaneId,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LayoutState {
    pub(super) tabs: Vec<Tab>,
    pub(super) groups: Vec<Group>,
    pub(super) launches: BTreeMap<PaneId, Launch>,
    pub(super) selected: Option<TabId>,
    next: u64,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            groups: Vec::new(),
            launches: BTreeMap::new(),
            selected: None,
            next: 1,
        }
    }
}

impl LayoutState {
    fn id(&mut self) -> anyhow::Result<u64> {
        let id = self.next;
        self.next = id.checked_add(1).context("Workspace IDs exhausted")?;
        Ok(id)
    }

    pub(super) fn split(
        &mut self,
        tab: TabId,
        at: PaneId,
        axis: Axis,
        launch: Launch,
    ) -> anyhow::Result<PaneId> {
        launch.validate()?;
        let pane = PaneId(self.id()?);
        let current = self.tab_mut(tab)?;
        ensure!(
            current.layout.order().len() < MAX_PANES,
            "Tab has too many Panes"
        );
        ensure!(current.layout.split(at, axis, pane), "Unknown Pane in Tab");
        current.focused = pane;
        self.selected = Some(tab);
        self.launches.insert(pane, launch);
        Ok(pane)
    }

    pub(super) fn add_tab(
        &mut self,
        name: String,
        launch: Launch,
        after: Option<TabId>,
    ) -> anyhow::Result<PaneId> {
        launch.validate()?;
        validate_name(&name)?;
        ensure!(self.tabs.len() < MAX_TABS, "Workspace has too many Tabs");
        let (index, group) = match after {
            Some(after) => {
                let (index, source) = self
                    .tabs
                    .iter()
                    .enumerate()
                    .find(|(_, tab)| tab.id == after)
                    .context("Unknown Tab ID")?;
                (index + 1, source.group)
            }
            None => (self.tabs.len(), None),
        };
        let pane = PaneId(self.id()?);
        let id = TabId(self.id()?);
        self.tabs.insert(
            index,
            Tab {
                id,
                name,
                group,
                layout: Layout::Pane(pane),
                focused: pane,
            },
        );
        self.selected = Some(id);
        self.launches.insert(pane, launch);
        Ok(pane)
    }

    pub(super) fn tab_mut(&mut self, id: TabId) -> anyhow::Result<&mut Tab> {
        self.tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .context("Unknown Tab ID")
    }

    pub(super) fn delete_tab(&mut self, id: TabId) -> anyhow::Result<Vec<PaneId>> {
        let index = self
            .tabs
            .iter()
            .position(|tab| tab.id == id)
            .context("Unknown Tab ID")?;
        let panes = self.tabs.remove(index).layout.order();
        for pane in &panes {
            self.launches.remove(pane);
        }
        if self.selected == Some(id) {
            self.selected = self
                .tabs
                .get(index)
                .or_else(|| self.tabs.last())
                .map(|tab| tab.id);
        }
        Ok(panes)
    }

    pub(super) fn apply(&mut self, edit: Edit) -> anyhow::Result<Vec<PaneId>> {
        match edit {
            Edit::CloseTab { tab } => return self.delete_tab(tab),
            Edit::ClosePane { pane } => {
                let tab = self
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.layout.contains(pane))
                    .context("Unknown Pane ID")?;
                if !tab.layout.remove(pane) {
                    let id = tab.id;
                    return self.delete_tab(id);
                }
                if tab.focused == pane {
                    tab.focused = tab.layout.first();
                }
                self.launches.remove(&pane);
                return Ok(vec![pane]);
            }
            Edit::Select { tab, pane } => {
                let shown = self.tab_mut(tab)?;
                ensure!(shown.layout.contains(pane), "Unknown Pane in Tab");
                shown.focused = pane;
                self.selected = Some(tab);
            }
            Edit::RenameTab { tab, name } => {
                validate_name(&name)?;
                self.tab_mut(tab)?.name = name;
            }
            Edit::MoveTab { tab, index } => {
                let from = self
                    .tabs
                    .iter()
                    .position(|entry| entry.id == tab)
                    .context("Unknown Tab ID")?;
                ensure!(index < self.tabs.len(), "Tab index is out of range");
                let tab = self.tabs.remove(from);
                self.tabs.insert(index, tab);
            }
            Edit::NewGroup { name, tab } => {
                validate_name(&name)?;
                ensure!(
                    self.groups.len() < MAX_GROUPS,
                    "Workspace has too many Groups"
                );
                let id = GroupId(self.id()?);
                self.groups.push(Group { id, name });
                if let Some(tab) = tab {
                    self.tab_mut(tab)?.group = Some(id);
                }
            }
            Edit::RenameGroup { group, name } => {
                validate_name(&name)?;
                self.groups
                    .iter_mut()
                    .find(|entry| entry.id == group)
                    .context("Unknown Group ID")?
                    .name = name;
            }
            Edit::DeleteGroup { group } => {
                let index = self
                    .groups
                    .iter()
                    .position(|entry| entry.id == group)
                    .context("Unknown Group ID")?;
                self.groups.remove(index);
                for tab in &mut self.tabs {
                    if tab.group == Some(group) {
                        tab.group = None;
                    }
                }
            }
            Edit::GroupTab { tab, group } => {
                ensure!(
                    group.is_none_or(|id| self.groups.iter().any(|entry| entry.id == id)),
                    "Unknown Group ID"
                );
                self.tab_mut(tab)?.group = group;
            }
            Edit::Resize {
                tab,
                first,
                second,
                ratio,
            } => {
                ensure!(
                    ratio.is_finite() && (0.0..1.0).contains(&ratio) && ratio > 0.0,
                    "Invalid split ratio"
                );
                ensure!(
                    self.tab_mut(tab)?.layout.resize((first, second), ratio),
                    "Unknown split"
                );
            }
            Edit::Swap { tab, first, second } => {
                let layout = &mut self.tab_mut(tab)?.layout;
                ensure!(
                    layout.contains(first) && layout.contains(second),
                    "Unknown Pane in Tab"
                );
                layout.swap(first, second);
            }
            Edit::NewTab { .. }
            | Edit::Split { .. }
            | Edit::Duplicate { .. }
            | Edit::DuplicateTab { .. }
            | Edit::Open { .. } => {
                unreachable!("runtime operations are handled before changing the layout")
            }
        }
        Ok(Vec::new())
    }

    pub(super) fn validate(&self) -> anyhow::Result<()> {
        use std::collections::BTreeSet;

        ensure!(self.next != 0, "Invalid next Workspace ID");
        ensure!(
            self.tabs.len() <= MAX_TABS && self.groups.len() <= MAX_GROUPS,
            "Workspace exceeds layout limits"
        );
        let mut ids = BTreeSet::new();
        let mut unique = |id| id > 0 && id < self.next && ids.insert(id);
        for group in &self.groups {
            validate_saved_name(&group.name)?;
            ensure!(unique(group.id.0), "Invalid or duplicate Group ID");
        }
        let mut pane_count = 0;
        for tab in &self.tabs {
            validate_saved_name(&tab.name)?;
            ensure!(unique(tab.id.0), "Invalid or duplicate Tab ID");
            ensure!(
                tab.group
                    .is_none_or(|id| self.groups.iter().any(|group| group.id == id)),
                "Unknown saved Group"
            );
            let panes = tab.layout.order();
            ensure!(
                tab.layout.valid_ratios() && panes.len() <= MAX_PANES,
                "Invalid saved split"
            );
            ensure!(panes.contains(&tab.focused), "Unknown saved focused Pane");
            for pane in panes {
                ensure!(unique(pane.0), "Invalid or duplicate Pane ID");
                self.launches
                    .get(&pane)
                    .context("Missing Pane launch data")?
                    .validate()?;
                pane_count += 1;
            }
        }
        ensure!(
            pane_count == self.launches.len(),
            "Unreferenced Pane launch data"
        );
        ensure!(
            self.selected.map_or(self.tabs.is_empty(), |id| self
                .tabs
                .iter()
                .any(|tab| tab.id == id)),
            "Unknown saved selected Tab"
        );
        Ok(())
    }
}

fn validate_name(name: &str) -> anyhow::Result<()> {
    ensure!(
        name.len() <= MAX_NAME_BYTES && !name.chars().any(char::is_control),
        "Invalid Workspace name"
    );
    Ok(())
}

fn validate_saved_name(name: &str) -> anyhow::Result<()> {
    // The Embedded workspace accepted names longer than the current edit limit.
    ensure!(
        !name.chars().any(char::is_control),
        "Invalid Workspace name"
    );
    if name.len() > MAX_NAME_BYTES {
        ensure!(
            name.len() < MAX_SAVED_NAME_JSON_BYTES
                && serde_json::to_vec(name)?.len() <= MAX_SAVED_NAME_JSON_BYTES,
            "Saved Workspace name exceeds {MAX_SAVED_NAME_JSON_BYTES} encoded bytes"
        );
    }
    Ok(())
}

mod legacy;
mod store;
pub(crate) use store::Workspace;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_names_use_the_encoded_budget_without_changing_the_edit_limit() {
        assert!(validate_name(&"a".repeat(MAX_NAME_BYTES)).is_ok());
        assert!(validate_name(&"a".repeat(MAX_NAME_BYTES + 1)).is_err());
        assert!(validate_saved_name(&"\"".repeat(511)).is_ok());
        assert!(validate_saved_name(&("\"".repeat(511) + "a")).is_err());
        assert!(validate_saved_name("invalid\nname").is_err());
    }

    #[test]
    fn adjacent_tab_inherits_group_without_changing_source_layout() {
        let launch = Launch {
            cwd: std::env::current_dir().unwrap(),
            program: Vec::new(),
            shell_integration: None,
        };
        let mut layout = LayoutState::default();
        let first = layout
            .add_tab("Source".into(), launch.clone(), None)
            .unwrap();
        let source = layout.selected.unwrap();
        layout
            .apply(Edit::NewGroup {
                name: "Group".into(),
                tab: Some(source),
            })
            .unwrap();
        let focused = layout
            .split(source, first, Axis::Horizontal, launch.clone())
            .unwrap();
        let group = layout.tabs[0].group;
        layout
            .add_tab("Following".into(), launch.clone(), None)
            .unwrap();
        let following = layout.selected.unwrap();
        let duplicate = layout.add_tab(String::new(), launch, Some(source)).unwrap();
        let inserted = &layout.tabs[1];
        assert_eq!(layout.tabs[0].layout.order(), vec![first, focused]);
        assert_eq!(inserted.layout.order(), vec![duplicate]);
        assert_eq!(inserted.group, group);
        assert_eq!(layout.selected, Some(inserted.id));
        assert_eq!(layout.tabs[2].id, following);
    }
}
