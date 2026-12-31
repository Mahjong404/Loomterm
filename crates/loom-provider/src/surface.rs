use crate::LocalBackend;
use loom_api::{
    Reply, ScrollAnchor, TerminalControl, TerminalViewSurface, ViewKey, ViewportSnapshot,
};
use loom_core::{FocusReport, ReadKey};
use loom_protocol::Action;
impl LocalBackend {
    pub fn watch_cursor(&self) -> String {
        self.0.state.cursor()
    }
    pub fn action(&mut self, action: Action) -> loom_protocol::Response {
        self.request(loom_protocol::Request {
            request_id: uuid::Uuid::now_v7().to_string(),
            action,
        })
    }
    pub fn instance_id(&self) -> &str {
        &self.0.hello.instance_id
    }
    pub fn gui_lease_id(&self) -> &str {
        &self.0.local.id
    }
    fn send_view(&mut self, v: &ViewKey, action: Action) -> Reply<()> {
        self.validate_view(v)?;
        self.request(loom_protocol::Request {
            request_id: uuid::Uuid::now_v7().to_string(),
            action,
        })
        .map(drop)
    }
}
impl TerminalViewSurface for LocalBackend {
    fn snapshot(&mut self, v: &ViewKey) -> Reply<ViewportSnapshot> {
        self.validate_view(v)?;
        self.project(&v.view_id)
    }
    fn image(&mut self, v: &ViewKey, revision: u64, version: u64) -> Reply<Vec<u8>> {
        self.validate_view(v)?;
        Ok(LocalBackend::image(self, &v.view_id, revision, version)?.to_vec())
    }
    fn scroll(&mut self, v: &ViewKey, anchor: ScrollAnchor) -> Reply<()> {
        let action = match anchor {
            ScrollAnchor::Tail => Action::Scroll {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                offset: 0,
            },
            ScrollAnchor::Relative(delta) => Action::Scroll {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                offset: delta,
            },
            ScrollAnchor::Absolute(offset) => Action::ScrollAbsolute {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                offset,
            },
        };
        self.send_view(v, action)
    }
    fn search(
        &mut self,
        v: &ViewKey,
        query: String,
        case_sensitive: bool,
        index: Option<usize>,
    ) -> Reply<loom_api::SearchResult> {
        self.validate_view(v)?;
        let value = self.request(loom_protocol::Request {
            request_id: uuid::Uuid::now_v7().to_string(),
            action: Action::Search {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                query,
                case_sensitive,
                index,
            },
        })?;
        serde_json::from_value(value).map_err(|_| loom_protocol::snapshot_required())
    }
    fn focus(&mut self, v: &ViewKey, report: &FocusReport, presented: &ReadKey) -> Reply<()> {
        self.send_view(
            v,
            Action::FocusReport {
                view_id: v.view_id.clone(),
                report: report.clone(),
                presented: presented.clone(),
            },
        )
    }
}

impl TerminalControl for LocalBackend {
    fn key(&mut self, v: &ViewKey, key: String, modifiers: u8) -> Reply<()> {
        self.send_view(
            v,
            Action::Key {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                key,
                modifiers,
            },
        )
    }
    fn resize(&mut self, v: &ViewKey, columns: u16, rows: u16) -> Reply<()> {
        self.send_view(
            v,
            Action::Resize {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                columns,
                rows,
            },
        )
    }
    fn mouse(&mut self, v: &ViewKey, event: loom_api::MouseInput) -> Reply<()> {
        self.send_view(
            v,
            Action::Mouse {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                event,
            },
        )
    }
    fn paste(&mut self, v: &ViewKey, revision: u64, text: String) -> Reply<()> {
        self.send_view(
            v,
            Action::Paste {
                view_id: v.view_id.clone(),
                target: v.terminal_id.clone(),
                revision,
                text,
            },
        )
    }
}
