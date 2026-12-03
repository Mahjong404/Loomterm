use gpui::Context;

use super::{pty::Shell, view::TerminalView};

impl TerminalView {
    pub(super) fn clear(&mut self, cx: &mut Context<Self>) {
        let reading = self
            .pty
            .with_metadata(|metadata| metadata.shell != Shell::Busy);
        loomterm_runtime::term::clear::history(&mut self.pty.term.lock(), reading);
        if self.finder.is_some() {
            self.search(false, cx);
        }
        cx.notify();
    }
}
