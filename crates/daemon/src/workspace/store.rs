use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{Edit, Launch, LayoutState, PaneId, PaneState, WorkspacePage};
use crate::{
    protocol::{Config, LaunchSpec, Palette, TerminalStatus},
    registry::Registry,
    server::desktop::Desktop,
};

const VERSION: u32 = 1;
const MAX_FILE: u64 = 8 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    layout: LayoutState,
}

pub(crate) struct Workspace {
    path: PathBuf,
    layout: LayoutState,
    revision: u64,
    live: BTreeMap<PaneId, String>,
    load_error: Option<String>,
    pending_folders: BTreeMap<PaneId, PathBuf>,
    handoff_panes: BTreeSet<PaneId>,
}

#[cfg(windows)]
pub(crate) struct PreparedHandoff {
    layout: LayoutState,
    pane: PaneId,
    terminal: String,
}

#[derive(Default)]
pub(crate) struct Change {
    pub pane: Option<PaneId>,
    pub created: Option<TerminalStatus>,
    pub stopping: Vec<TerminalStatus>,
}

impl Workspace {
    pub(crate) fn load(root: &Path) -> Self {
        Self::read(root).unwrap_or_else(|error| Self {
            path: root.join("workspace.json"),
            layout: LayoutState::default(),
            revision: 0,
            live: BTreeMap::new(),
            load_error: Some(format!("{error:#}")),
            pending_folders: BTreeMap::new(),
            handoff_panes: BTreeSet::new(),
        })
    }

    fn read(root: &Path) -> anyhow::Result<Self> {
        let path = root.join("workspace.json");
        let (layout, imported) = match fs::File::open(&path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(MAX_FILE + 1)
                    .read_to_end(&mut bytes)
                    .with_context(|| format!("Read {}", path.display()))?;
                ensure!(
                    bytes.len() as u64 <= MAX_FILE,
                    "Workspace file exceeds its size limit"
                );
                let document: Document = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Decode {}", path.display()))?;
                ensure!(
                    document.version == VERSION,
                    "Unsupported workspace version {}",
                    document.version
                );
                document
                    .layout
                    .validate()
                    .with_context(|| format!("Validate {}", path.display()))?;
                (document.layout, false)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let legacy = if crate::default_root().is_ok_and(|default| default == root) {
                    let config = if let Some(isolated) = std::env::var_os("LOOMTERM_ROOT") {
                        Some(PathBuf::from(isolated).join("config"))
                    } else {
                        dirs::config_dir()
                    };
                    if let Some(config) = config {
                        super::legacy::load(&config.join("Loomterm").join("sessions.json"))?
                    } else {
                        None
                    }
                } else {
                    None
                };
                let imported = legacy.is_some();
                (legacy.unwrap_or_default(), imported)
            }
            Err(error) => return Err(error).with_context(|| format!("Open {}", path.display())),
        };
        let mut workspace = Self {
            path,
            layout,
            revision: 0,
            live: BTreeMap::new(),
            load_error: None,
            pending_folders: BTreeMap::new(),
            handoff_panes: BTreeSet::new(),
        };
        if imported {
            workspace.commit(workspace.layout.clone(), false)?;
        }
        Ok(workspace)
    }

    pub(crate) fn page(
        &self,
        offset: usize,
        revision: Option<u64>,
    ) -> anyhow::Result<WorkspacePage> {
        self.check_loaded()?;
        ensure!(
            revision.is_none_or(|value| value == self.revision),
            "Workspace changed; refresh the layout"
        );
        let tab = self.layout.tabs.get(offset).cloned();
        let panes = tab.as_ref().map_or_else(Vec::new, |tab| {
            tab.layout
                .order()
                .into_iter()
                .map(|id| PaneState {
                    id,
                    terminal: self.live.get(&id).cloned(),
                })
                .collect()
        });
        Ok(WorkspacePage {
            revision: self.revision,
            count: self.layout.tabs.len(),
            selected: self.layout.selected,
            groups: if offset == 0 {
                self.layout.groups.clone()
            } else {
                Vec::new()
            },
            tab,
            panes,
        })
    }

    pub(crate) fn create(
        &mut self,
        launch: LaunchSpec,
        registry: &mut Registry,
        desktop: &Arc<Desktop>,
    ) -> anyhow::Result<TerminalStatus> {
        if self.load_error.is_some() {
            return registry.create_launch(launch, desktop);
        }
        let mut next = self.layout.clone();
        let pane = next.add_tab(String::new(), Launch::from_spec(&launch), None)?;
        self.create_bound(next, pane, launch, registry, desktop)
    }

    #[cfg(windows)]
    pub(crate) fn prepare_handoff(
        &self,
        terminal: String,
        cwd: PathBuf,
    ) -> anyhow::Result<PreparedHandoff> {
        self.check_loaded()?;
        let launch = Launch {
            cwd,
            program: Vec::new(),
            shell_integration: None,
        };
        let mut layout = self.layout.clone();
        let pane = layout.add_tab(String::new(), launch, None)?;
        Ok(PreparedHandoff {
            layout,
            pane,
            terminal,
        })
    }

    #[cfg(windows)]
    pub(crate) fn commit_handoff(&mut self, handoff: PreparedHandoff) {
        let PreparedHandoff {
            layout,
            pane,
            terminal,
        } = handoff;
        self.layout = layout;
        self.revision = self.revision.wrapping_add(1);
        self.live.insert(pane, terminal);
        self.handoff_panes.insert(pane);
    }

    fn create_bound(
        &mut self,
        next: LayoutState,
        pane: PaneId,
        launch: LaunchSpec,
        registry: &mut Registry,
        desktop: &Arc<Desktop>,
    ) -> anyhow::Result<TerminalStatus> {
        let status = registry.create_launch(launch, desktop)?;
        if let Err(error) = self.commit(next, true) {
            let _ = registry.close(&status.terminal);
            return Err(error);
        }
        self.live.insert(pane, status.terminal.clone());
        Ok(status)
    }

    fn duplicate_launch(&self, pane: PaneId, registry: &Registry) -> anyhow::Result<Launch> {
        let mut launch = self
            .layout
            .launches
            .get(&pane)
            .context("Unknown Pane ID")?
            .clone();
        if let Some(cwd) = self
            .live
            .get(&pane)
            .and_then(|id| registry.local_folder(id))
        {
            let prior = std::mem::replace(&mut launch.cwd, cwd);
            if launch.validate().is_err() {
                launch.cwd = prior;
            }
        }
        Ok(launch)
    }

    pub(crate) fn edit(
        &mut self,
        expected: u64,
        edit: Edit,
        registry: &mut Registry,
        desktop: &Arc<Desktop>,
        options: (Option<Config>, Option<Palette>),
    ) -> anyhow::Result<Change> {
        self.check_loaded()?;
        ensure!(
            expected == self.revision,
            "Workspace changed; refresh the layout"
        );
        let mut next = self.layout.clone();
        let configured = |launch: Launch| {
            let mut spec = launch.spec();
            (spec.config, spec.palette) = options;
            spec
        };
        let (pane, launch) = match edit {
            Edit::NewTab { name, launch } => (next.add_tab(name, launch.clone(), None)?, launch),
            Edit::Split {
                tab,
                pane,
                axis,
                launch,
            } => (next.split(tab, pane, axis, launch.clone())?, launch),
            Edit::Duplicate { tab, pane, axis } => {
                let launch = self.duplicate_launch(pane, registry)?;
                (next.split(tab, pane, axis, launch.clone())?, launch)
            }
            Edit::DuplicateTab { tab } => {
                let source = next.tab_mut(tab)?.focused;
                let launch = self.duplicate_launch(source, registry)?;
                (
                    next.add_tab(String::new(), launch.clone(), Some(tab))?,
                    launch,
                )
            }
            Edit::Open { pane } => {
                if let Some(id) = self.live.get(&pane) {
                    ensure!(
                        !registry.owns_runtime(id),
                        "Pane already owns a live Terminal"
                    );
                }
                let launch = next.launches.remove(&pane).context("Unknown Pane ID")?;
                let status = registry.create_launch(configured(launch), desktop)?;
                self.live.insert(pane, status.terminal.clone());
                self.revision = self.revision.wrapping_add(1);
                return Ok(Change {
                    pane: Some(pane),
                    created: Some(status),
                    ..Change::default()
                });
            }
            other => {
                let removed = next.apply(other)?;
                self.commit(next, true)?;
                let stopping = removed
                    .into_iter()
                    .filter_map(|pane| {
                        self.handoff_panes.remove(&pane);
                        self.live.remove(&pane)
                    })
                    .filter_map(|id| registry.close(&id).ok())
                    .filter_map(|(status, first)| first.then_some(status))
                    .collect();
                return Ok(Change {
                    stopping,
                    ..Change::default()
                });
            }
        };
        let status = self.create_bound(next, pane, configured(launch), registry, desktop)?;
        Ok(Change {
            pane: Some(pane),
            created: Some(status),
            ..Change::default()
        })
    }

    pub(crate) fn pane_for_terminal(&self, terminal: &str) -> Option<PaneId> {
        self.live
            .iter()
            .find_map(|(pane, id)| (id == terminal).then_some(*pane))
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn note_folder(&mut self, terminal: &str, folder: PathBuf) {
        if let Some(pane) = self.pane_for_terminal(terminal)
            && let Some(launch) = self.layout.launches.get(&pane)
        {
            let mut updated = launch.clone();
            updated.cwd = folder;
            if updated.cwd == launch.cwd {
                self.pending_folders.remove(&pane);
            } else if updated.validate().is_ok() {
                self.pending_folders.insert(pane, updated.cwd);
            }
        }
    }

    pub(crate) fn has_pending_folders(&self) -> bool {
        !self.pending_folders.is_empty()
    }

    pub(crate) fn save_folders(&mut self) -> anyhow::Result<()> {
        if self.has_pending_folders() {
            self.commit(self.layout.clone(), false)?;
        }
        Ok(())
    }

    fn check_loaded(&self) -> anyhow::Result<()> {
        if let Some(error) = &self.load_error {
            anyhow::bail!("Workspace unavailable: {error}");
        }
        Ok(())
    }

    pub(crate) fn forget_terminal(&mut self, terminal: &str) -> bool {
        if let Some(pane) = self.pane_for_terminal(terminal) {
            self.live.remove(&pane);
            if self.handoff_panes.remove(&pane) {
                let _ = self.layout.apply(Edit::ClosePane { pane });
                self.pending_folders.remove(&pane);
            }
            self.revision = self.revision.wrapping_add(1);
            return true;
        }
        false
    }

    fn commit(&mut self, mut next: LayoutState, layout_changed: bool) -> anyhow::Result<()> {
        for (pane, folder) in &self.pending_folders {
            if let Some(launch) = next.launches.get_mut(pane) {
                launch.cwd.clone_from(folder);
            }
        }
        let mut saved = next.clone();
        for &pane in &self.handoff_panes {
            if saved.launches.contains_key(&pane) {
                saved.apply(Edit::ClosePane { pane })?;
            }
        }
        let document = Document {
            version: VERSION,
            layout: saved,
        };
        let bytes = serde_json::to_vec(&document)?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE,
            "Workspace file exceeds its size limit"
        );
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce)
            .map_err(|error| anyhow::anyhow!("Create workspace save name: {error}"))?;
        let temp = self
            .path
            .with_extension(format!("{:032x}.tmp", u128::from_le_bytes(nonce)));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .with_context(|| format!("Create {}", temp.display()))?;
        let write = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = write.and_then(|()| fs::rename(&temp, &self.path));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result.with_context(|| format!("Save {}", self.path.display()))?;
        self.layout = next;
        self.pending_folders.clear();
        if layout_changed {
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }
}
