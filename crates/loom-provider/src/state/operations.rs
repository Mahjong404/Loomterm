use super::*;
use loom_protocol::Result;

impl State {
    pub(super) fn workspace(&self) -> &Workspace {
        self.unsaved
            .as_ref()
            .unwrap_or_else(|| self.store.workspace())
    }

    pub(super) fn persist(&mut self, next: Workspace) -> Result<()> {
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
                return Ok(json!({"workspace":w,"pending":pending,"attached":self.attached}));
            }
            Action::GroupCreate { name } => {
                let id = format!("g_{}", Uuid::now_v7());
                w.create_group(id.clone(), name.clone())
                    .map_err(|code| LoomError::new(code, "group_create"))?;
                self.store.save_workspace(&w)?;
                return Ok(json!({"group_id":id,"layout_rev":w.layout_rev}));
            }
            Action::GroupAssign { target, group } => w
                .assign_group(target, group.as_deref())
                .map_err(|code| LoomError::new(code, "group_assign"))?,
            Action::GroupDelete { target } => w
                .delete_group(target)
                .map_err(|code| LoomError::new(code, "group_delete"))?,
            Action::PaneDetach { target } => layout::remove(&mut w, |p| &p.id == target)?,
            Action::TabDetach { target } => {
                w.remove_tab(target).map_err(|_| layout::missing())?;
            }
            Action::Split { target, other } => layout::split(&mut w, target, other)?,
            Action::TabClose { target } => {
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
        Ok(json!({"layout_rev":w.layout_rev}))
    }
}
