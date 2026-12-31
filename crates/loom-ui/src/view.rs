//! Short-lived borrow of just the input and presentation capabilities.
use loom_api::{Reply, ScrollAnchor, TerminalView, ViewKey, ViewportSnapshot};
use loom_core::{FocusReport, ReadKey};

/// The canvas cannot end a terminal, even when its backend owns the PTY.
///
/// ```compile_fail,E0599
/// fn forbidden(view: &mut loom_ui::UiTerminalView<'_>) { view.kill("t"); }
/// ```
pub struct UiTerminalView<'a> {
    backend: &'a mut dyn TerminalView,
    key: &'a ViewKey,
}

impl<'a> UiTerminalView<'a> {
    pub fn new(backend: &'a mut dyn TerminalView, key: &'a ViewKey) -> Self {
        Self { backend, key }
    }
    pub fn snapshot(&mut self) -> Reply<ViewportSnapshot> {
        self.backend.snapshot(self.key)
    }
    pub fn image(&mut self, revision: u64, version: u64) -> Reply<Vec<u8>> {
        self.backend.image(self.key, revision, version)
    }
    pub fn scroll(&mut self, anchor: ScrollAnchor) -> Reply<()> {
        self.backend.scroll(self.key, anchor)
    }
    pub fn search(
        &mut self,
        query: String,
        case_sensitive: bool,
        index: Option<usize>,
    ) -> Reply<loom_api::SearchResult> {
        self.backend.search(self.key, query, case_sensitive, index)
    }
    pub fn focus(&mut self, report: &FocusReport, presented: &ReadKey) -> Reply<()> {
        self.backend.focus(self.key, report, presented)
    }
    pub fn key(&mut self, key: String, modifiers: u8) -> Reply<()> {
        self.backend.key(self.key, key, modifiers)
    }
    pub fn mouse(&mut self, event: loom_api::MouseInput) -> Reply<()> {
        self.backend.mouse(self.key, event)
    }
    pub fn paste(&mut self, revision: u64, text: String) -> Reply<()> {
        self.backend.paste(self.key, revision, text)
    }
    pub fn resize(&mut self, columns: u16, rows: u16) -> Reply<()> {
        self.backend.resize(self.key, columns, rows)
    }
}
