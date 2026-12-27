use crate::{
    DesktopState, WorkspaceView,
    i18n::Key,
    workspace::{panes, terminal},
};
use gpui::{Context, SystemNotification, Window};
use loom_core::{AgentFact, AgentStateRecord};

fn tag(record: &AgentStateRecord) -> String {
    format!(
        "loom-agent-{}-{}",
        record.session_id, record.published_epoch
    )
}
impl WorkspaceView {
    pub(crate) fn alerts(&self, data: &DesktopState, cx: &mut Context<Self>) {
        if self.data.gui_lease_id != data.gui_lease_id || self.data.agents == data.agents {
            return;
        }
        for r in &data.agents {
            let label = match r.fact {
                AgentFact::Blocked => Key::Blocked,
                AgentFact::Done if r.unread() => Key::Done,
                AgentFact::Error if r.unread() => Key::Error,
                _ => continue,
            };
            if self.data.agents.iter().any(|old| {
                old.session_id == r.session_id && old.published_epoch == r.published_epoch
            }) {
                continue;
            }
            // Avoid disclosing terminal output, cwd or agent reasons on the lock screen.
            cx.show_system_notification(SystemNotification {
                tag: tag(r).into(),
                title: "Loomterm".into(),
                body: format!("{} · {}", self.tr(Key::AgentStatus), self.tr(label)).into(),
                actions: vec![],
            });
        }
    }
    pub fn open_alert(&mut self, notification: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.data.agents.iter().find(|r| tag(r) == notification) else {
            return;
        };
        let key = r.read_key();
        let Some((tab, pane)) = self.data.workspace.tabs.iter().find_map(|tab| {
            panes(tab)
                .into_iter()
                .find(|p| terminal(p) == &key.terminal_id)
                .map(|p| (tab.id.clone(), p.id.clone()))
        }) else {
            return;
        };
        self.select(tab, pane, cx);
        self.publication = Some(key);
        window.activate_window();
        window.focus(&self.focus, cx);
    }
}
