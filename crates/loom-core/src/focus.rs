use crate::{AgentSession, AgentSessionId, AgentStateRecord, PaneId, ReadKey, TabId, TerminalId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FocusReport {
    pub gui_lease_id: String,
    pub window_id: String,
    pub tab_id: Option<TabId>,
    pub pane_id: Option<PaneId>,
    pub window_focused: bool,
    pub modal_occluded: bool,
    pub surface_ready: bool,
    pub focus_epoch: u64,
}

/// A provider-owned binding for one live view. A binding change must also
/// advance the focus floor to fence reports already in flight for that view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FocusBinding {
    pub gui_lease_id: String,
    pub window_id: String,
    pub tab_id: TabId,
    pub pane_id: PaneId,
    pub terminal_id: TerminalId,
    pub session_id: AgentSessionId,
}

#[derive(Debug, Default)]
pub struct FocusTracker {
    binding: Option<FocusBinding>,
    epoch: u64,
    visible: bool,
}

impl FocusTracker {
    pub fn bind(&mut self, binding: FocusBinding, focus_floor: u64) {
        self.epoch = focus_floor;
        self.binding = Some(binding);
        self.visible = false;
    }

    /// Call on lease loss, disconnect, detach or provider replacement.
    pub fn invalidate(&mut self) {
        self.binding = None;
        self.visible = false;
    }

    pub(crate) fn visible(&self, r: &AgentStateRecord) -> bool {
        self.visible
            && self
                .binding
                .as_ref()
                .is_some_and(|b| b.terminal_id == r.terminal_id && b.session_id == r.session_id)
    }

    /// The provider resolves the displayed publication independently. A newer
    /// focus loss takes effect even when no matching pixels are available.
    pub fn report(
        &mut self,
        report: &FocusReport,
        presented: &ReadKey,
        session: &mut AgentSession,
    ) -> bool {
        let Some(b) = &self.binding else { return false };
        if report.gui_lease_id != b.gui_lease_id
            || report.window_id != b.window_id
            || report.focus_epoch <= self.epoch
        {
            return false;
        }
        self.epoch = report.focus_epoch;
        self.visible = report.window_focused
            && !report.modal_occluded
            && report.surface_ready
            && report.tab_id.as_ref() == Some(&b.tab_id)
            && report.pane_id.as_ref() == Some(&b.pane_id)
            && presented.terminal_id == b.terminal_id
            && presented.session_id == b.session_id
            && session.record().read_key() == *presented;
        self.visible && session.mark_read(presented)
    }
}
