use super::*;
use loom_protocol::Result;

impl State {
    pub(super) fn metadata(&self, id: &str) -> serde_json::Value {
        let Some(t) = self.live.get(id) else {
            return json!({"terminal_id":id,"running":false});
        };
        let (title, cwd, remote) = t.pty.with_metadata(|m| {
            let (cwd, remote) = m.effective_folder();
            (
                m.title.chars().take(128).collect::<String>(),
                cwd.to_path_buf(),
                remote.is_some(),
            )
        });
        let cwd = cwd.to_str().filter(|path| path.len() <= 1024);
        json!({"terminal_id":id,"running":true,"title":title,"cwd":cwd,"remote":remote,
        "desktop_control": self.controls.get(id).is_some_and(|c| c.held_by_desktop(self)),
        "control": self.controls.get(id).map(|c| c.status())})
    }

    pub(super) fn metadata_map<'a>(
        &self,
        ids: impl Iterator<Item = &'a String>,
    ) -> serde_json::Map<String, serde_json::Value> {
        ids.map(|id| (id.clone(), self.metadata(id))).collect()
    }

    pub(crate) fn workspace(&self) -> &Workspace {
        self.unsaved
            .as_ref()
            .unwrap_or_else(|| self.store.workspace())
    }

    pub(super) fn persist(&mut self, next: Workspace) -> Result<()> {
        self.journal.publish("layout", "", None);
        if let Err(e) = self.store.save_workspace(&next) {
            self.storage_error = Some(e.clone());
            self.unsaved = Some(next);
            return Err(e);
        }
        Ok(())
    }

    pub(super) fn layout_action(&mut self, action: &Action) -> Response {
        let mut w = self.workspace().clone();
        match action {
            Action::Layout => {
                let mut pending = Vec::new();
                for tab in &w.tabs {
                    for id in layout::work(&w, &tab.id)? {
                        if !self.live.contains_key(&id) {
                            pending.push(id)
                        }
                    }
                }
                let metadata = self.metadata_map(self.live.keys());
                return Ok(
                    json!({"metadata":metadata,"workspace":w,"pending":pending,"attached":self.attached}),
                );
            }
            Action::GroupCreate { name, .. } => {
                let id = format!("g_{}", Uuid::now_v7());
                w.create_group(id.clone(), name.clone())
                    .map_err(|code| LoomError::new(code, "group_create"))?;
                self.store.save_workspace(&w)?;
                self.journal.publish("layout", "", None);
                return Ok(json!({"group_id":id,"layout_rev":w.layout_rev}));
            }
            Action::GroupAssign { target, group, .. } => {
                w.assign_group(target, group.as_deref())
                    .map_err(|code| LoomError::new(code, "group_assign"))?
            }
            Action::GroupDelete { target, .. } => w
                .delete_group(target)
                .map_err(|code| LoomError::new(code, "group_delete"))?,
            Action::PaneAttach {
                target,
                terminal_id,
                axis,
                ..
            } => {
                if !self.live.contains_key(terminal_id) {
                    return Err(layout::missing());
                }
                layout::insert(&mut w, target, *axis, terminal_id)?;
            }
            Action::TabAttach { target, .. } => {
                if !self.live.contains_key(target) {
                    return Err(layout::missing());
                }
                let tab_id = if w.tabs.iter().any(|tab| tab.id == *target) {
                    format!("tab_{}", Uuid::now_v7())
                } else {
                    target.clone()
                };
                w.add_tab(Tab::terminal(
                    tab_id,
                    format!("pane_{target}"),
                    target.clone(),
                ))
                .map_err(|code| LoomError::new(code, "tab_attach"))?;
            }
            Action::PaneClose {
                target, terminate, ..
            } => {
                let id = layout::terminal(layout::find_pane(&w, target)?);
                if let Some(terminal) = self.live.get_mut(id) {
                    if !terminate {
                        return Err(LoomError::new(ErrorCode::Busy, "active_terminal"));
                    }
                    terminal.stop();
                    return Ok(json!({"stopping":[id],"layout_rev":w.layout_rev}));
                }
                layout::remove(&mut w, |p| &p.id == target)?;
            }
            Action::PaneDetach { target, .. } => layout::remove(&mut w, |p| &p.id == target)?,
            Action::TabDetach { target, .. } => {
                w.remove_tab(target).map_err(|_| layout::missing())?;
            }
            Action::Split { target, other, .. } => layout::split(&mut w, target, other)?,
            Action::TabClose { target, .. } => {
                let ids = layout::work(&w, target)?;
                let mut stopping = Vec::new();
                let mut absent = Vec::new();
                for id in ids {
                    if let Some(terminal) = self.live.get_mut(&id) {
                        terminal.stop();
                        stopping.push(id);
                    } else {
                        absent.push(id)
                    }
                }
                // A stop acknowledgement is not an exit. Retain each pane
                // until the runtime has actually reported completion.
                if !absent.is_empty() {
                    layout::remove(&mut w, |p| {
                        absent.iter().any(|id| layout::terminal(p) == id)
                    })?;
                    self.persist(w)?;
                }
                return Ok(json!({"stopping":stopping,"already_ended":absent}));
            }
            _ => return Err(layout::missing()),
        }
        self.store.save_workspace(&w)?;
        self.journal.publish("layout", "", None);
        Ok(json!({"layout_rev":w.layout_rev}))
    }
}
