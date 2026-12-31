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
fn alert_label(r: &AgentStateRecord, previous: &[AgentStateRecord]) -> Option<Key> {
    let label = match r.fact {
        AgentFact::Blocked => Key::Blocked,
        AgentFact::Error => Key::Error,
        AgentFact::Done if r.unread() => Key::Done,
        _ => return None,
    };
    let duplicate = previous
        .iter()
        .any(|old| old.session_id == r.session_id && old.published_epoch == r.published_epoch);
    (!duplicate).then_some(label)
}

impl WorkspaceView {
    pub(crate) fn alerts(&self, data: &DesktopState, cx: &mut Context<Self>) {
        if self.data.gui_lease_id != data.gui_lease_id || self.data.agents == data.agents {
            return;
        }
        for r in &data.agents {
            let Some(label) = alert_label(r, &self.data.agents) else {
                continue;
            };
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

#[test]
fn attention_notifies_even_when_visible_and_only_once_per_publication() {
    let session = loom_core::AgentSession::new("t".into(), "s".into());
    let mut r = session.record().clone();
    r.published_epoch = 1;
    for fact in [AgentFact::Blocked, AgentFact::Error] {
        r.fact = fact;
        assert!(alert_label(&r, &[]).is_some());
        assert!(alert_label(&r, std::slice::from_ref(&r)).is_none());
    }
    r.fact = AgentFact::Done;
    assert!(alert_label(&r, &[]).is_none());
    r.unread_epoch = Some(1);
    assert!(matches!(alert_label(&r, &[]), Some(Key::Done)));
}
