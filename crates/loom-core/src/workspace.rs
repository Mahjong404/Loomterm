use crate::{ErrorCode, GroupId, PaneId, TabId, TerminalId};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub layout_rev: u64,
    pub tabs: Vec<Tab>,
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    // Single source of membership. Group deletion never deletes work.
    pub group_id: Option<GroupId>,
    pub layout: SplitLayout,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SplitLayout {
    Leaf(Pane),
    Split {
        axis: Axis,
        first: Box<Self>,
        second: Box<Self>,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub id: PaneId,
    pub content: ContentRef,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ContentRef {
    Terminal(TerminalRef),
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalRef {
    pub terminal_id: TerminalId,
}

impl Tab {
    pub fn terminal(id: TabId, pane_id: PaneId, terminal_id: TerminalId) -> Self {
        Self {
            id,
            group_id: None,
            layout: SplitLayout::Leaf(Pane {
                id: pane_id,
                content: ContentRef::Terminal(TerminalRef { terminal_id }),
            }),
        }
    }
}

impl Workspace {
    pub fn validate(&self) -> Result<(), ErrorCode> {
        let mut groups = BTreeSet::new();
        for g in &self.groups {
            if g.id.trim().is_empty() || g.name.trim().is_empty() || !groups.insert(&g.id) {
                return Err(ErrorCode::Conflict);
            }
        }
        let mut tabs = BTreeSet::new();
        let mut panes = BTreeSet::new();
        for t in &self.tabs {
            if t.id.trim().is_empty()
                || !tabs.insert(&t.id)
                || t.group_id.as_ref().is_some_and(|id| !groups.contains(id))
            {
                return Err(ErrorCode::Conflict);
            }
            t.layout.visit(&mut |p| {
                let ContentRef::Terminal(target) = &p.content;
                if p.id.trim().is_empty()
                    || target.terminal_id.trim().is_empty()
                    || !panes.insert(&p.id)
                {
                    return Err(ErrorCode::Conflict);
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn advance(&mut self) -> Result<(), ErrorCode> {
        self.layout_rev = self.layout_rev.checked_add(1).ok_or(ErrorCode::Conflict)?;
        Ok(())
    }
    fn check_group(&self, id: Option<&str>) -> Result<(), ErrorCode> {
        if id.is_some_and(|id| !self.groups.iter().any(|g| g.id == id)) {
            return Err(ErrorCode::NotFound);
        }
        Ok(())
    }
    pub fn add_tab(&mut self, tab: Tab) -> Result<(), ErrorCode> {
        self.check_group(tab.group_id.as_deref())?;
        self.tabs.push(tab);
        if let Err(err) = self.validate().and_then(|()| self.advance()) {
            self.tabs.pop();
            return Err(err);
        }
        Ok(())
    }

    pub fn remove_tab(&mut self, id: &str) -> Result<Tab, ErrorCode> {
        let index = self
            .tabs
            .iter()
            .position(|t| t.id == id)
            .ok_or(ErrorCode::NotFound)?;
        self.advance()?;
        Ok(self.tabs.remove(index))
    }

    pub fn create_group(&mut self, id: GroupId, name: String) -> Result<(), ErrorCode> {
        if id.trim().is_empty() || name.trim().is_empty() || self.groups.iter().any(|g| g.id == id)
        {
            return Err(ErrorCode::Conflict);
        }
        self.advance()?;
        self.groups.push(Group { id, name });
        Ok(())
    }
    pub fn list_groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn assign_group(&mut self, tab_id: &str, group_id: Option<&str>) -> Result<(), ErrorCode> {
        self.check_group(group_id)?;
        let index = self
            .tabs
            .iter()
            .position(|t| t.id == tab_id)
            .ok_or(ErrorCode::NotFound)?;
        if self.tabs[index].group_id.as_deref() != group_id {
            self.advance()?;
            self.tabs[index].group_id = group_id.map(String::from);
        }
        Ok(())
    }
    pub fn delete_group(&mut self, id: &str) -> Result<(), ErrorCode> {
        let index = self
            .groups
            .iter()
            .position(|g| g.id == id)
            .ok_or(ErrorCode::NotFound)?;
        self.advance()?;
        self.groups.remove(index);
        for tab in &mut self.tabs {
            if tab.group_id.as_deref() == Some(id) {
                tab.group_id = None;
            }
        }
        Ok(())
    }
}

impl SplitLayout {
    pub(crate) fn visit<'a, E>(
        &'a self,
        f: &mut impl FnMut(&'a Pane) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Leaf(p) => f(p),
            Self::Split { first, second, .. } => {
                first.visit(f)?;
                second.visit(f)
            }
        }
    }
}

impl<'de> Deserialize<'de> for Workspace {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored {
            layout_rev: u64,
            tabs: Vec<Tab>,
            groups: Vec<Group>,
        }
        let Stored {
            layout_rev,
            tabs,
            groups,
        } = Stored::deserialize(d)?;
        let workspace = Self {
            layout_rev,
            tabs,
            groups,
        };
        workspace
            .validate()
            .map_err(|_| serde::de::Error::custom("invalid_workspace"))?;
        Ok(workspace)
    }
}
